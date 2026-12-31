# Visual tests

`crates/ui/tests/visual.rs` renders each entry of `gargouille_ui::stories::stories()` in both
themes and compares it with `crates/ui/tests/goldens/<story>-<light|dark>.png`.

What makes an image reproducible:

- **The renderer:** Mesa's software Vulkan (lavapipe) from one pinned build, wgpu's
  [`gfx-rs/ci-build` build31](https://github.com/gfx-rs/ci-build/releases/tag/build31)
  (Mesa 26.2.6), checked against its SHA-256 digest. It is the only Vulkan driver the test sees,
  and its vector width is fixed (`LP_NATIVE_VECTOR_WIDTH=256`). It needs `libLLVM.so.22.1`.
- **The fonts:** Inter (Regular, Medium, SemiBold), JetBrains Mono and Gargouille Emoji (a
  subset of Noto Color Emoji), bundled in `crates/ui/assets/fonts` (SIL Open Font License).
- **The rest:** the versions in `Cargo.lock`, no motion (but for the `-moving` stories
  `stories::moving` names: motion on, captured `stories::MOVING_FOR` after they open, on the
  test's clock), the story's fixed size, and the pointer outside the window, unless `stories::pointer` rests it on an element of the story (by
  its id) to show what hover shows; Tab pressed first for the stories `stories::tabs` names, to show
  what the keyboard focuses.

The comparison allows a difference of 2 per colour channel, and up to 16 pixels beyond it
(`TOLERANCE` in `visual.rs`). On a mismatch, the rendered image goes to
`target/tmp/visual/actual/` and the difference, with differing pixels in red, to
`target/tmp/visual/diff/`. CI draws the stories in four shards (`visual (k/4)`, every fourth
story each: `cargo xtask visual --shard k/4`), and the `visual` check passes when all of them do;
a failed shard uploads both as its `visual-images-<k>` artifact.

### Changing a component

1. Change it, then `cargo xtask bless --container`: it draws every story in the visual container
   (below) and copies the images that differ into `tests/goldens/`. Name stories to draw only
   those (`cargo xtask bless --container tabs-menu tag`: each a part of story names, and each must
   match one) when the change can't reach the others; a change to tokens or the theme reaches
   every story. A renamed or removed story leaves its goldens: every run lists them as `ORPHAN`
   and refuses to bless until they are deleted.
2. Look at the changed goldens (`git status`, an image viewer) and commit them with the change: a
   changed golden is reviewed like code. CI's `visual` then passes on the first push.

A new story has no golden: it is blessed the same way.

Two pull requests can each pass `visual` and still break main together. This happens when one
blesses a story that the other changes the drawing of: a row, a token, the title bar. Before
merging a pull request that is behind main, check whether main changed a component its stories
draw (`git diff --name-only <head>...origin/main`). If it did, rebase and bless those stories
again. After such a merge, watch main's `visual`.

The fallback, without podman: push, let the `visual` job fail, look at the `visual-images-<k>`
artifacts of that run (`actual/` and `diff/`), then `cargo xtask bless --from-run <run id>`
copies every shard's images into `tests/goldens/` (it uses the [GitHub
CLI](https://cli.github.com)).

### Running it locally

`cargo xtask visual --container` runs the test in `ci/visual.Containerfile` with podman: the
CI runner's Ubuntu 26.04 and libraries, the toolchain of `rust-toolchain.toml`, and the pinned
Mesa. The image is built on first use, and again when the Containerfile or the toolchain changes.
The container has its own target directory and cargo home, so it never touches `target/`: one
target volume per checkout (`gargouille-visual-target-<folder>-<hash>`, labelled with the
checkout's path), so worktrees don't rebuild after each other, and one shared cargo home
(`gargouille-visual-cargo`). `cargo xtask visual --prune` removes the target volumes whose
checkout is gone, and the shared `gargouille-visual-target` of before.
Its images are CI's, and only they, or CI's own, are blessed.

`cargo xtask visual`, without the container, downloads the pinned Mesa build into `target/` and
runs the test with it. It needs a Linux host providing `libLLVM.so.22.1`, like the CI runner.

To look at images while changing a component, without the pinned Mesa:
`cargo test -p gargouille-ui --features test-support --test visual` renders every story with the
host's Vulkan driver into `target/tmp/visual/actual/`; `-- <filter>…` renders only the stories whose name
holds one of them (`-- markdown icons`), to look at a few quickly; a filter that matches none fails. The images are close to CI's, not equal:
review them, never bless them.

Windows has no offscreen renderer in gpui-kit, and macOS draws through Metal: neither renders
goldens.
