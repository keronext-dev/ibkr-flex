# Release process

Release preparation and tagging are manual. The public release workflow runs on
GitHub Actions. Its use of the current stable Rust toolchain and hosted runners
does not guarantee byte-for-byte reproducible builds.

## Verify a published release

From the same release download the archive, its `.sigstore.json` bundle and the
matching `.cdx.json` SBOM and its bundle. Install Cosign using the
[Sigstore instructions](https://docs.sigstore.dev/cosign/system_config/installation/).
For example, replace the filenames and tag below with the selected release:

```bash
tag=vX.Y.Z
archive="ibkr-flex-${tag}-linux-x86_64.tar.gz"
sbom="ibkr-flex-${tag}-linux-x86_64.cdx.json"
identity="https://github.com/keronext-dev/ibkr-flex/.github/workflows/release.yml@refs/tags/${tag}"
for file in "$archive" "$sbom"; do
  cosign verify-blob --bundle "${file}.sigstore.json" \
    --certificate-identity "$identity" \
    --certificate-oidc-issuer https://token.actions.githubusercontent.com "$file"
done
```

Verify the archive before extraction. `SHA256SUMS` also has a signature bundle;
its hashes alone do not authenticate a download. GitHub build provenance can be
checked independently with the [GitHub CLI](https://cli.github.com/):

```bash
gh attestation verify "$archive" --repo keronext-dev/ibkr-flex \
  --signer-workflow keronext-dev/ibkr-flex/.github/workflows/release.yml \
  --source-ref "refs/tags/${tag}"
```

The CycloneDX 1.5 SBOM describes the target-specific Cargo dependency graph for
the default build features. It is not a complete inventory of native libraries
or the operating system. The provenance and signature associate artifacts with
the workflow identity; they do not prove the absence of vulnerabilities or
protect against a compromised trusted workflow. GitHub Actions, Sigstore's
public trust services and transparency log are external dependencies. These
signatures are not Windows Authenticode or Apple notarization.
The development version ends in `-SNAPSHOT`; a published version does not.
Tags are immutable and use the `v` prefix. Never reuse a published version or
move, delete or overwrite a published tag.

The scripts use only Git, Cargo and the project's existing quality checks.
They fetch the relevant remote references before validating the branch, never
push anything, and restore `Cargo.toml` and `Cargo.lock` if a validation fails
before the versioning commit is created.

## Step 1 — Prepare the release

Start from a clean and synchronized `dev` branch whose package version ends in
`-SNAPSHOT`.

```bash
git switch dev
git pull --ff-only origin dev

./scripts/release/version.sh prepare-release

git push origin dev
```

For example, `0.1.0-alpha.3-SNAPSHOT` becomes `0.1.0-alpha.3` in a commit
named `chore(release): prepare v0.1.0-alpha.3`. The script updates both Cargo
files, verifies that the root package version is identical in both files,
verifies the locked dependency graph and runs the local quality checks.
It neither creates nor pushes a tag.

## Step 2 — Merge the release

Create a pull request from `dev` to `main`. Wait for all required CI checks,
review it and merge it.

## Step 3 — Prepare the release tag

```bash
git switch main
git pull --ff-only origin main

./scripts/release/prepare-tag.sh
```

The script requires a clean, synchronized `main`, a valid non-SNAPSHOT Cargo
version and an unused tag locally and on `origin`. It creates an annotated
local tag, prints its commit SHA and the exact publication command.

## Step 4 — Publish the release

```bash
git push origin v0.1.0-alpha.3
```

Pushing the tag triggers the release pipeline. Wait for it to finish and
verify the release and all expected binaries before continuing.

## Step 5 — Synchronize the development branch

```bash
git switch dev
git pull --ff-only origin dev
git merge main
git push origin dev
```

## Step 6 — Prepare the next development version

Provide the next version explicitly, without `-SNAPSHOT`, so alpha, beta, RC
and stable transitions remain deliberate.

```bash
./scripts/release/version.sh next-development 0.1.0-alpha.4

git push origin dev
```

The command verifies that the former release tag exists on `origin`, that
`main` was integrated into `dev`, and that the supplied version is strictly
greater under SemVer. It also synchronizes the root package version in
`Cargo.lock` and refuses to commit if it differs from `Cargo.toml`. It creates
`chore(version): prepare 0.1.0-alpha.4-SNAPSHOT`. Development then resumes on
`0.1.0-alpha.4-SNAPSHOT`.

## Pipeline guarantees

The release workflow only accepts a `v*` tag whose commit is reachable from
`main` and whose text exactly matches the Cargo package version. It rejects
SNAPSHOT versions, reruns quality checks and the security/licence audit, then
builds and smoke-tests every selected platform before publishing a draft
release and its checksummed archives. A tag is never pushed by the scripts.

## Windows runtime qualification

The `x86_64-pc-windows-msvc` target statically links the Microsoft C runtime.
The distributed executable therefore does not require the user to install a
Visual C++ Redistributable. This target-specific setting does not affect Linux
or macOS builds.

The Windows release job extracts the ZIP archive, inspects that extracted PE
file, and rejects imports of `VCRUNTIME`, `MSVCP`, `MSVCR`, `UCRTBASE` and
other Visual C++ runtime DLLs. It then runs `--version`, `--help`, a
non-interactive validation scenario, and an interactive-startup scenario from
the extracted executable. Successful Cargo compilation alone is not release
qualification.

Windows system DLLs required by the OS (for example `KERNEL32.dll` and
`BCRYPT.dll`) remain normal platform dependencies. The supported qualification
environment is a maintained Windows x64 installation with no development tools
or separately installed Visual C++ runtime. Before publishing a release, run
the same archive on that clean VM and confirm that `--version`, `--help`, and
the interactive menu start as expected.

The scripts can be checked without any project release through:

```bash
./scripts/release/test-scripts.sh
```

It creates only a temporary Git repository and a temporary bare `origin`.
