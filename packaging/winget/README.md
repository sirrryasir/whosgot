# winget

The winget manifest is not stored in this repository. For each release, open a pull request
against `microsoft/winget-pkgs` with the manifests for the id `Devports.Devports`:

1. Download `devports-x86_64-pc-windows-msvc.msi` and `devports-aarch64-pc-windows-msvc.msi`
   from the GitHub Release, plus the `.sha256` files next to them.
2. Run `wingetcreate update Devports.Devports --version <version> --urls <x64 msi url> <arm64 msi url> --submit`
   (for the first release use `wingetcreate new <x64 msi url>` instead).
3. Check that the pull request passes the winget validation pipeline.

The installer type is `wix` (the MSI that dist builds). The release job can run step 2 once a
`WINGET_TOKEN` secret holds a token that can open pull requests on a fork of `winget-pkgs`.
