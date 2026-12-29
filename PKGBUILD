# Maintainer: Lectern contributors
# Builds from this source tree: run `makepkg -si` in the project directory.
# The one for a release is packaging/aur/PKGBUILD.
pkgname=lectern
pkgver=1.0.0
pkgrel=1
pkgdesc="Audiobook player with sleep timer, automatic cover art and volume boost (GTK4/libadwaita)"
arch=('x86_64')
url="https://github.com/dork40/lectern"
license=('GPL-3.0-or-later')
depends=(
  'glibc'
  'libgcc'
  'glib2'
  'graphene'
  'hicolor-icon-theme'
  'cairo'
  'gtk4'
  'libadwaita'
  'gdk-pixbuf2'
  'pango'
  'sqlite'
  'gstreamer'
  'gst-plugins-base'
  'gst-plugins-base-libs'
  'gst-plugins-good'
  'gst-plugins-bad'
  'gst-plugins-ugly'
  'gst-libav'
  'swh-plugins'      # look-ahead limiter + compressor for the volume boost
)
makedepends=('cargo' 'glib2-devel')
optdepends=('playerctl: control playback from the command line'
            'owntone-server: AirPlay TVs and speakers, e.g. Roku TVs (AUR)'
            'avahi: needed by OwnTone to find AirPlay devices')
options=('!lto' '!debug')  # Cargo does its own; makepkg's breaks the C parts
source=()
sha256sums=()

prepare() {
  rm -rf "$srcdir/$pkgname"
  mkdir -p "$srcdir/$pkgname"
  cp -r "$startdir"/{crates,data,lectern,Cargo.toml,Cargo.lock,LICENSE} "$srcdir/$pkgname/"
  cd "$srcdir/$pkgname"
  export RUSTUP_TOOLCHAIN=stable
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

_build_env() {
  export RUSTUP_TOOLCHAIN=stable CARGO_TARGET_DIR=target
  # the build folder doesn't belong in the program
  export RUSTFLAGS="--remap-path-prefix=$srcdir=/usr/src --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
}

build() {
  cd "$srcdir/$pkgname"
  _build_env
  cargo build --frozen --release -p lectern
}

check() {
  cd "$srcdir/$pkgname"
  _build_env
  cargo test --frozen --release
}

package() {
  cd "$srcdir/$pkgname"
  install -Dm755 target/release/lectern -t "$pkgdir/usr/bin/"
  install -Dm644 data/io.github.dork40.Lectern.desktop -t "$pkgdir/usr/share/applications/"
  install -Dm644 data/io.github.dork40.Lectern.metainfo.xml -t "$pkgdir/usr/share/metainfo/"
  install -Dm644 data/icons/hicolor/scalable/apps/io.github.dork40.Lectern.svg \
    -t "$pkgdir/usr/share/icons/hicolor/scalable/apps/"
  install -Dm644 data/icons/hicolor/symbolic/apps/io.github.dork40.Lectern-symbolic.svg \
    -t "$pkgdir/usr/share/icons/hicolor/symbolic/apps/"
  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}
