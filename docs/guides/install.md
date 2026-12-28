# Installing a release build

Each version tag builds a release with one download, for Linux x86-64:
`lasercraft-<version>-x86_64-unknown-linux-gnu.tar.gz`. It holds `lasercraft`,
`lasercraft-cli`, `lasercraft-mcp`, `lasercraft-simulator` and the icon. There
is no download for Windows or macOS at the moment.

## Linux

Unpack the tarball anywhere and run `./lasercraft`. It needs the same system
libraries as a source build (`scripts/bootstrap-ubuntu.sh` lists them).

## Making a release

See [releasing.md](releasing.md). A tag such as `v0.1.1` builds the
package, publishes the crates to crates.io and creates the GitHub Release with
the package attached. Run the workflow by hand (Actions > release > Run
workflow) to build the package without making a release.
