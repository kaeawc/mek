// What a pull request to tinkworks/mek has to pass, as mek itself runs it (docs/design.md).
// `lockRules()` is the one function that needs no machine, so it is the one that exists so far.
// The rest of what `.github/workflows/ci.yml` checks still comes from there, not from this file.
await lockRules();
