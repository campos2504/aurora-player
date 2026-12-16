#!/usr/bin/env bash
# Gera todos os ícones do Aurora a partir dos SVGs desta pasta.
# Os arquivos gerados ficam versionados (o CI não precisa rodar este script).
#
# Requisitos: um renderizador de SVG com suporte a filtros — `resvg`
# (cargo install resvg) ou `rsvg-convert` (librsvg) —, ImageMagick (`magick`)
# e, no macOS, `iconutil` para o .icns.
#
# Uso (na raiz do repositório): packaging/icon/build-icons.sh
set -euo pipefail
cd "$(dirname "$0")/../.."

ICON=packaging/icon
render() { # render <svg> <tamanho> <saída.png>
  if command -v resvg >/dev/null; then
    resvg -w "$2" -h "$2" "$1" "$3"
  elif command -v rsvg-convert >/dev/null; then
    rsvg-convert -w "$2" -h "$2" "$1" -o "$3"
  else
    echo "instale resvg (cargo install resvg) ou rsvg-convert" >&2
    exit 1
  fi
}
# 16 px tem um desenho próprio alinhado aos pixels; 24–32 px, um glifo simplificado.
source_for() {
  if [ "$1" -le 16 ]; then echo "$ICON/aurora-16.svg"
  elif [ "$1" -le 32 ]; then echo "$ICON/aurora-small.svg"
  else echo "$ICON/aurora.svg"; fi
}

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

render "$ICON/aurora.svg" 1024 "$ICON/aurora-1024.png"

# Linux (hicolor) — inclui o SVG para temas que preferem o escalável.
for s in 16 22 24 32 48 64 128 256 512; do
  dir=packaging/linux/icons/hicolor/${s}x${s}/apps
  mkdir -p "$dir"
  render "$(source_for "$s")" "$s" "$dir/aurora-player.png"
done
mkdir -p packaging/linux/icons/hicolor/scalable/apps
cp "$ICON/aurora.svg" packaging/linux/icons/hicolor/scalable/apps/aurora-player.svg

# Windows (.ico com 16–256 px; 256 px em PNG comprimido).
ico_parts=()
for s in 16 20 24 32 40 48 64 96 128 256; do
  render "$(source_for "$s")" "$s" "$TMP/ico-$s.png"
  ico_parts+=("$TMP/ico-$s.png")
done
mkdir -p packaging/windows
magick "${ico_parts[@]}" packaging/windows/aurora.ico

# macOS (.icns): no Mac todos os tamanhos mantêm a margem e a sombra do squircle.
if command -v iconutil >/dev/null; then
  set_dir="$TMP/Aurora.iconset"
  mkdir -p "$set_dir"
  for s in 16 32 128 256 512; do
    render "$ICON/aurora.svg" "$s" "$set_dir/icon_${s}x${s}.png"
    render "$ICON/aurora.svg" $((s * 2)) "$set_dir/icon_${s}x${s}@2x.png"
  done
  iconutil -c icns "$set_dir" -o packaging/macos/Aurora.icns
else
  echo "aviso: iconutil indisponível; packaging/macos/Aurora.icns não foi atualizado" >&2
fi

# Ícone Liquid Glass do macOS 26+ (fonte: packaging/macos/AppIcon.icon, editável no Icon Composer).
# O Assets.car compilado fica versionado porque o runner do CI pode não ter o Xcode 26+.
if xcrun --find actool >/dev/null 2>&1; then
  car=$(mktemp -d)
  xcrun actool packaging/macos/AppIcon.icon --compile "$car" --platform macosx \
    --minimum-deployment-target 11.0 --app-icon AppIcon --output-partial-info-plist "$car/p.plist" >/dev/null
  cp "$car/Assets.car" packaging/macos/Assets.car
  rm -rf "$car"
else
  echo "aviso: actool indisponível; packaging/macos/Assets.car não foi atualizado" >&2
fi

echo "ícones gerados."
