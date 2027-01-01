# Release

1. Change the version in `VERSION`, `Cargo.toml` and `Cargo.lock`, in one pull request.
2. After the merge, wait for `check` on `main`. It runs on macOS, Linux and Windows.
3. Push the tag, `v` and the version. Only an admin can. `release` tests and builds the program on each system, tries the packed file there, and puts everything in a draft.
4. Download the draft and start the program from it. Then publish.
5. Run `update` in [homebrew-tap](https://github.com/Archee-Studio/homebrew-tap) and [scoop-bucket](https://github.com/Archee-Studio/scoop-bucket). Each installs the new version first and saves it only if it works.

| File | For |
| --- | --- |
| `anticook-VERSION-SYSTEM.tar.gz`, `.zip` | the program, `LICENSE` and `NOTICE` |
| `anticook.rb` | Homebrew |
| `anticook.json` | Scoop |
| `checksums.txt` | the SHA-256 of each download |

Once published, GitHub locks the tag and the files. Anyone can check that a download was built here, from this code: `gh attestation verify FILE --repo Archee-Studio/anticook`.

The Linux program is linked with musl, so it runs on any distribution. The package is called `anticook` and the command `cook`. Homebrew's `cookcli` has a command of that name too, so only one of them can be linked.
