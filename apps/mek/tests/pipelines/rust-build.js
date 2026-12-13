// What a pull request to tinkworks/rust-build has to pass.
const { rust, tla, loom } = await plan({
  // A change here runs every check. So does a file that nothing below covers.
  full: [".github/workflows/ci.yml", "mek/**", "ci/**"],
  nothing: ["docs/**", "changelog.d/**", "web/**", ".claude/**"],
  check: {
    rust: { paths: ["**/*.rs", "**/Cargo.toml", "Cargo.lock", "*.md", "docs/benchmarks.md", "scripts/**", ".github/**"] },
    tla: { paths: ["docs/verification/**", "scripts/verify.sh"] },
    loom: { paths: ["crates/rb-core/src/**", "Cargo.lock", "scripts/verify.sh"] },
  },
});

await Promise.all([
  // Compiles nothing.
  format(),
  format({ files: ["desktop/src/main.rs"] }),
  textLint(),
  repoRules(),
  lockRules({ warn: ["duplicate", "source"], second: "desktop/Cargo.lock" }),
  dependencyPolicy(),
  unusedDependencies(),
  script("scripts/check-unsafe.sh"),
  script("scripts/lint.sh", { args: ["--require", "scripts"] }),
  script("scripts/verify.sh", { when: tla, args: ["--require", "tla"] }),

  // Compiles: only when something the Rust checks read has changed.
  lint({ when: rust }),
  lint({ when: rust, features: "all" }),
  lint({ when: rust, features: "all", target: "aarch64-apple-darwin" }),
  lint({ when: rust, features: "all", target: "x86_64-pc-windows-msvc" }),
  docs({ when: rust, features: "all" }),
  test({ when: rust, env: { PBT_SEED: "20261212" } }),
  script("scripts/verify.sh", { when: loom, args: ["--require", "loom"] }),

  // A crate that is already released must not break its users by accident.
  ...(change.labels.includes("breaking-change") ? [] : [publicApi()]),
]);
