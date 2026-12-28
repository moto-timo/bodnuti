# bodnuti Plugin for Claude Code

Review Yocto Project and OpenEmbedded patch series with
[bodnuti](https://github.com/moto-timo/bodnuti) before you send them, or check
a series posted on lore. bodnuti runs patchtest, oelint-adv, shellcheck, the
leftover-file check, the line-length, license and CVE_CHECK_IGNORE checks and
the documentation checks, and reports only what the series adds.

## Installation

```
/plugin marketplace add moto-timo/bodnuti
/plugin install bodnuti@bodnuti
```

## Skills

- `bodnuti`: runs bodnuti on a series in a container.
- `yocto-review-rules`: the rules OpenEmbedded maintainers apply in review,
  condensed from their inline comments on the lists, one file per topic in
  `skills/yocto-review-rules/rules/`. Claude reads the files for what a
  change touches when it reviews or writes a recipe, class or patch file,
  and looks for the five kinds of defect in `classes.md`. bodnuti's
  model review builds in the same files. No container needed.

## Requirements

- podman or docker. The script uses podman when both are installed.
- git and Python 3 (standard library only).
- Network: `ghcr.io` to pull the image (about 850 MB), and `lore.kernel.org`
  to check a series by Message-ID.

## Script

`skills/bodnuti/scripts/bodnuti_run.py`:

```
bodnuti_run.py --repo <layer> --range origin/master..HEAD
bodnuti_run.py --repo <layer> --mbox 0001-*.patch
bodnuti_run.py --repo <layer> --message-id <Message-ID>
```

- `--tag`: `latest` (default) is the newest release; `main` is bodnuti's main
  branch; or a release such as `0.3.0`. All tags have amd64 and arm64 images.
- `--oecore`: an openembedded-core checkout, for patchtest on other layers.
- `--kind`, `--base`, `--release`, `--staging`, `--json` are passed to
  `bodnuti check`.
- With `--range`, the base defaults to the start of the range. bodnuti then
  checks for the latest Yocto release; use `--release` for a series that
  targets another one, such as `--release scarthgap`.
- `--oelint-config`: an oelint-adv configuration file, for a layer with its own
  variables or machines. The `.json` files beside it are copied too, so its
  `constantmods` can name them by relative path.
- `--no-network`: run the container without network, for example for private
  layers, because oelint-adv fetches each `HOMEPAGE`. The image is still pulled
  if needed. Not with `--message-id`.

The script copies the layer to a standalone clone in a temporary directory,
so your checkout is never changed. Exit status: 0 clean, 1 findings, 2 a
checker could not run.

## Tests

Run from the plugin directory. They run no container.

```
python3 -m unittest discover -s skills/bodnuti/tests
```

`evals/` holds real patches from 26 November 2026, each with what a
review must find, or must not claim (`trap-*`), for `claude plugin eval`,
which runs each case with and without the plugin and grades the answers
with a model; it uses your Claude account:

```
claude plugin eval . --model sonnet --judge-model sonnet --runs 3 --no-publish
```

Mail addresses and names in the cases are placeholders.

## License

MIT OR Apache-2.0, the same as bodnuti. See `LICENSE-MIT` and
`LICENSE-APACHE` at the top of the repository.
