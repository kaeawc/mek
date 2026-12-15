// What a pull request to tinkworks/mek has to pass, as mek itself runs it (docs/design.md).
// The functions that need no machine exist: `plan`, `lockRules` and `repoRules`.
// The rest of what `.github/workflows/ci.yml` checks (format, lint, test and the rest, which need a
// machine) still comes from there, not from this file, until those functions exist (#50).
const { rust } = await plan({
  // A change here runs every check. So does a file that nothing below covers.
  full: [".github/workflows/ci.yml", "mek/**", "ci/**"],
  nothing: ["docs/**"],
  check: {
    rust: {
      paths: [
        "**/*.rs",
        "**/Cargo.toml",
        "Cargo.lock",
        ".github/**",
        "apps/**",
        "ci/**",
        "crates/**",
        "mek/**",
        "scripts/**",
        "Cargo.toml",
        "Makefile",
        "clippy.toml",
        "deny.toml",
        "repo-rules.toml",
        "rust-toolchain.toml",
      ],
    },
  },
});

await Promise.all([
  // Compiles nothing.
  repoRules(),
  lockRules({ when: rust }),
]);
