#!/usr/bin/env bash
# One-time setup of a Mac as a mek runner (docs/runners.md): per slot, a hidden user with no login
# shell, its directory under /var/mek, its own rustup and cargo-nextest in the cache `mek job` puts
# first on PATH, and sudoers lines that let you start `mek job` as it and nothing else, and let it run
# its command in the group `_meknonet`, whose network pf cuts off but loopback (loaded at every boot).
# Run it as yourself; sudo asks for your password. Running it again changes nothing that is set.
# Usage: scripts/mac-runner-setup.sh [SLOTS]   (default 1)
set -euo pipefail

slots=${1:-1}
mek=/usr/local/bin/mek
# The version ci/tools.txt pins.
nextest=0.9.152

[[ $(uname -s) == Darwin ]] || {
  echo "a Mac runner is set up on macOS" >&2
  exit 1
}
# The install hint names rust-toolchain.toml's channel: bump it with that file.
[[ -x $mek ]] || {
  echo "install mek at $mek first:" >&2
  echo "  rustup toolchain install 1.100.1 --profile minimal && cargo +1.100.1 install --locked --git https://github.com/tinkworks/mek mek && sudo install -m 755 ~/.cargo/bin/mek $mek" >&2
  echo "  (cargo install builds with your default toolchain, not the one mek pins in rust-toolchain.toml)" >&2
  exit 1
}

# The no-network group: pf drops what its sockets send anywhere but loopback. `mek job` runs a job's
# command in it (`sudo -g _meknonet`), as the slot's user; fetching, before that, keeps the network.
group=_meknonet
if ! dscl . -read "/Groups/$group" >/dev/null 2>&1; then
  sudo dseditgroup -o create -r "mek job, no network" "$group"
fi
anchor=/etc/pf.anchors/mek
printf '%s\n' "# mek job's commands: nothing but loopback (scripts/mac-runner-setup.sh)" \
  "block return out quick on ! lo0 proto { tcp, udp } all group $group" | sudo tee "$anchor" >/dev/null
# Apple's /etc/pf.conf loads every anchor under com.apple/, so nothing of it changes.
load=(/sbin/pfctl -E -a com.apple/mek -f "$anchor")
sudo tee /Library/LaunchDaemons/dev.mek.pf.plist >/dev/null <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>dev.mek.pf</string>
  <key>ProgramArguments</key>
  <array><string>${load[0]}</string><string>-E</string><string>-a</string><string>com.apple/mek</string><string>-f</string><string>$anchor</string></array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
PLIST
sudo "${load[@]}" 2>/dev/null

users=()
for n in $(seq 1 "$slots"); do
  user="_mekjob$n"
  dir="/var/mek/$n"
  if ! id "$user" >/dev/null 2>&1; then
    # A random password nobody keeps: the account is only ever reached through sudo.
    sudo sysadminctl -addUser "$user" -fullName "mek job $n" -shell /usr/bin/false -home "$dir" -password "$(openssl rand -hex 24)"
    sudo dscl . create "/Users/$user" IsHidden 1
  fi
  sudo mkdir -p "$dir/cache"
  sudo chown -R "$user" "$dir"
  sudo chmod 700 "$dir"
  # rustup with no toolchain (a job's `rustup show` installs what the repository pins, once per slot),
  # and cargo-nextest, as the slot's user.
  sudo -u "$user" env HOME="$dir" CARGO_HOME="$dir/cache/cargo" RUSTUP_HOME="$dir/cache/rustup" NEXTEST="$nextest" sh -c '
    set -e
    [ -x "$CARGO_HOME/bin/rustup" ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain none
    [ -x "$CARGO_HOME/bin/cargo-nextest" ] || curl -LsSf "https://get.nexte.st/$NEXTEST/mac" | tar zxf - -C "$CARGO_HOME/bin"
  '
  users+=("$user")
done

allowed=$(
  IFS=,
  echo "${users[*]}"
)
{
  echo "$(id -un) ALL=($allowed) NOPASSWD:SETENV: $mek job *"
  for user in "${users[@]}"; do
    echo "$user ALL=($user : $group) NOPASSWD:SETENV: ALL"
  done
} | sudo tee /etc/sudoers.d/mek-runner >/dev/null
sudo chmod 440 /etc/sudoers.d/mek-runner
sudo visudo -cf /etc/sudoers.d/mek-runner
# The check: a slot's user in the group reaches nothing outside this Mac.
if sudo -u "${users[0]}" -g "$group" /usr/bin/nc -z -G 3 1.1.1.1 443 2>/dev/null; then
  echo "pf doesn't cut $group off: check \`sudo pfctl -a com.apple/mek -sr\`" >&2
  exit 1
fi
echo "ready: $slots slot(s) under /var/mek, their commands with no network"
