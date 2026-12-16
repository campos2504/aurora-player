#!/usr/bin/env bash
# Monta o Aurora.app (com ícone, assinatura ad-hoc) e o DMG com atalho para Aplicativos.
# Uso (na raiz do repositório): packaging/macos/package.sh <saída> <binário> [binário…]
# Com mais de um binário (ex.: arm64 e x86_64), junta-os num binário universal (lipo).
set -euo pipefail

out=${1:?uso: $0 <saída> <binário> [binário…]}
shift
[ $# -ge 1 ] || { echo "informe ao menos um binário" >&2; exit 2; }
version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
arch=$([ $# -gt 1 ] && echo universal || lipo -archs "$1" | tr ' ' '-')

mkdir -p "$out"
app="$out/Aurora.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create "$@" -output "$app/Contents/MacOS/aurora-player"
sed "s/__VERSION__/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
cp packaging/macos/Aurora.icns "$app/Contents/Resources/Aurora.icns"
# Ícone Liquid Glass (macOS 26+); o .icns fica como fallback para versões antigas.
cp packaging/macos/Assets.car "$app/Contents/Resources/Assets.car"
plutil -lint "$app/Contents/Info.plist" >/dev/null
codesign --force --deep --sign - "$app"
codesign --verify --strict "$app"

# DMG: o app, um atalho para /Applications e o ícone do volume.
dmg="$out/Aurora-$version-macOS-$arch.dmg"
stage=$(mktemp -d)
rw="$stage/rw.dmg"
mkdir "$stage/root"
cp -R "$app" "$stage/root/"
ln -s /Applications "$stage/root/Applications"
cp packaging/macos/Aurora.icns "$stage/root/.VolumeIcon.icns"
hdiutil create -quiet -volname Aurora -srcfolder "$stage/root" -fs HFS+ -format UDRW -ov "$rw"
mount=$(hdiutil attach -nobrowse -noautoopen "$rw" | awk -F'\t' '/\/Volumes\//{print $NF}')
# Bit "custom icon" no volume, para o Finder usar o .VolumeIcon.icns.
if command -v SetFile >/dev/null; then
  SetFile -a C "$mount"
else
  xcrun SetFile -a C "$mount" 2>/dev/null || echo "aviso: SetFile indisponível; DMG sem ícone de volume" >&2
fi
hdiutil detach -quiet "$mount"
rm -f "$dmg"
hdiutil convert -quiet "$rw" -format UDZO -imagekey zlib-level=9 -o "$dmg"
rm -rf "$stage"
hdiutil verify -quiet "$dmg"
echo "$dmg"
