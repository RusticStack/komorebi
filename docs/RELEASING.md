# Releasing Komorebi

Two flows: the local signed flow used so far, and the future flow with code
signing by SignPath. In both, the in-app update signature (Ed25519) is made
by the maintainer on a local machine, never in CI.

## What the in-app update checks

The in-app update (Settings > About) installs only an installer whose
SHA-256 matches the published `.sha256` and whose Ed25519 signature
verifies against the public key compiled into `src/update.rs`. The
signature covers the version and the hash, so an older installer cannot be
served as a newer one. This is separate from Authenticode (the Windows
code signature): Authenticode tells Windows who published the file, the
Ed25519 signature tells Komorebi that the update came from its maintainer.

The private key is read from
`%USERPROFILE%\.komorebi-release\update-signing.key`, made once with
`cargo run --example sign_update -- keygen` (it refuses to overwrite an
existing key and prints only the public key). Keep it out of the
repository and back it up offline: losing it means shipping a new public
key by hand. It never goes to CI.

## Build and verify a local release

Start from a clean checkout of the reviewed commit. Match the package
versions, the top dated section of `CHANGELOG.md` and the English and
Portuguese release text in the app. Use that changelog section for the
release notes. Run `pwsh -File scripts/ci-local.ps1` before tagging. This
includes the release build and both boot checks. The release job does
not rerun the tests.

The `komorebi-gpui` package builds `komorebi.exe`. Keep that filename for
existing shortcuts, Windows startup and the `mailto:` registration. With
the default Cargo target directory, prepare the installer on the
maintainer's machine. If using Authenticode, sign the executable with
`scripts/sign.ps1` before this step.

```powershell
$v = (cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json).packages |
    Where-Object name -eq 'komorebi' | Select-Object -ExpandProperty version
if (!$v) { throw 'No Komorebi version found' }
$installer = "dist\komorebi-$v-setup.exe"
pwsh scripts/build-installer.ps1 -Exe target\release\komorebi.exe -Version $v
if ($LASTEXITCODE) { throw 'Installer build failed' }
```

Apply any Authenticode signature to the installer now. Sign and verify
the final installer bytes for the in-app updater.

```powershell
cargo run --locked --example sign_update -- sign $installer $v
if ($LASTEXITCODE) { throw 'Update signing failed' }
cargo run --locked --example sign_update -- verify $installer $v
if ($LASTEXITCODE) { throw 'Update verification failed' }
```

Use the **Package** step in [release.yml](../.github/workflows/release.yml)
as the file list for the portable ZIP. Include the same executable used
in the installer. Generate `SHA256SUMS` from the final files after signing.
Keep unrelated builds out of the release directory.

Check for an existing draft before creating one for tag `v<version>`.
The tag workflow can create a draft with unsigned packages. Confirm the
tag points to the reviewed commit and check the draft's notes and assets
before publishing. The updater and website together need these five files.

- `komorebi-<version>-setup.exe`
- `komorebi-<version>-setup.exe.sha256`
- `komorebi-<version>-setup.exe.sig`
- `komorebi-<version>-portable-x64.zip`
- `SHA256SUMS` with entries for both downloads

## Refresh the website after publication

1. Confirm that `gh api repos/RusticStack/komorebi/releases/latest --jq .tag_name`
   returns the new stable tag. Download the published packages and check
   both hashes and the installer signature. Check **Settings > About >
   Check for updates** on an older install.
2. In [komorebi-website](https://github.com/RusticStack/komorebi-website),
   unset `KOMOREBI_UPSTREAM_LOCAL` and `KOMOREBI_UPSTREAM_OFFLINE`. Run
   `pnpm sync:upstream` and review `git diff -- upstream`. A normal build
   can fall back to the last snapshot. Only the explicit sync updates the
   committed copy of the release, changelog, privacy notice and README.
3. Update the English and European Portuguese summaries in
   `src/views/Changelog.astro` and the affected help pages. Follow the
   website README to test both online and offline builds. Submit those
   changes and the snapshot together in a pull request.
4. After deployment, check the [downloads](https://komorebi.rusticstack.com/download),
   [English changelog](https://komorebi.rusticstack.com/changelog),
   [Portuguese changelog](https://komorebi.rusticstack.com/pt/changelog)
   and [RSS feed](https://komorebi.rusticstack.com/releases.xml). Verify
   the latest version, filenames and hashes against the published assets.

## The CI build (`.github/workflows/release.yml`)

It runs when a `v*` tag is pushed and by hand (Actions > Release > Run
workflow). It never publishes a release. It runs on a GitHub-hosted Windows
runner and does:

1. `scripts/find-fxc.ps1`, the release build
   (`cargo build --release --locked -p komorebi-gpui`), the size check
   (`cargo xtask size`: komorebi.exe at most 21,500,000 bytes), its
   manifest, and the boot checks on WARP (an empty cache and a seeded one).
2. Uploads the unsigned `komorebi.exe` as the artifact `unsigned-exe`.
3. Builds the installer around it with Inno Setup (installed through
   Chocolatey if the image lacks it) and uploads it as `unsigned-installer`.
4. Builds the portable zip, the debug symbols (`komorebi.pdb`) and
   `SHA256SUMS`, and keeps everything as the workflow artifact
   `komorebi-<version>`.
5. On a tag or a manual run with `create_draft` ticked, checks for an
   existing release or draft with that tag. If it finds one, it leaves
   the files untouched and keeps the new packages in the workflow artifacts.
   Otherwise it creates a draft with this version's `CHANGELOG.md` section
   as the notes. A tag that differs from the Cargo version of the
   `komorebi` package fails the run.

The artifact names are stable so that a SignPath signing request can point
at them.

## The future flow with SignPath

Free code signing is provided by SignPath.io, certificate by SignPath
Foundation, once the application for the open-source programme is
approved. Until then the signing steps in the workflow stay commented out
and releases are unsigned.

One-time setup:

1. In SignPath, create the project and a signing policy, and connect the
   GitHub repository as a trusted build system (the artifacts must come
   from GitHub Actions in this repository).
2. Add the repository secret `SIGNPATH_API_TOKEN`.
3. In `release.yml`, uncomment the two marked SignPath steps and replace
   the placeholders `organization-id`, `project-slug` and
   `signing-policy-slug`.

Then a release goes like this:

1. Update the Cargo version and `CHANGELOG.md`, merge through a pull
   request, and push the tag `v<version>`.
2. The workflow builds, signs `komorebi.exe` through SignPath, builds the
   installer around the signed exe, and signs the installer. The signing
   requests are approved by the approver (Mario Silva) in SignPath. The
   installer wraps the exe, so the exe is signed first.
3. Download the signed installer from the draft release or the workflow
   artifacts. On the maintainer's machine make the update signature on
   those exact bytes:
   `cargo run --example sign_update -- sign komorebi-<version>-setup.exe <version>`.
4. Add the installer (signed), its `.sha256` and `.sig` to the draft
   release under exactly those names, regenerate `SHA256SUMS` for the
   files you ship, check with `sign_update -- verify`, and publish the
   draft.
5. Check Settings > About > Check for updates on an older install.

Roles in the signing policy: author and approver is Mario Silva. The
README's "Code signing policy" section and [PRIVACY.md](../PRIVACY.md) are
the public statements and must be kept in line with this page.
