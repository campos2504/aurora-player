#!/bin/sh
# Instala o Aurora só para o usuário atual (em ~/.local), sem precisar de root.
#   ./install.sh              instala ou atualiza
#   ./install.sh --uninstall  remove
# Para outro destino: PREFIX=/opt/aurora ./install.sh
set -eu

PREFIX="${PREFIX:-$HOME/.local}"
HERE="$(cd "$(dirname "$0")" && pwd)"
APP=aurora-player
SIZES="16 22 24 32 48 64 128 256 512"

refresh() {
  command -v update-desktop-database >/dev/null 2>&1 &&
    update-desktop-database -q "$PREFIX/share/applications" 2>/dev/null || true
  command -v gtk-update-icon-cache >/dev/null 2>&1 &&
    gtk-update-icon-cache -q -t "$PREFIX/share/icons/hicolor" 2>/dev/null || true
}

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$PREFIX/bin/$APP" "$PREFIX/share/applications/$APP.desktop" \
    "$PREFIX/share/icons/hicolor/scalable/apps/$APP.svg"
  for s in $SIZES; do
    rm -f "$PREFIX/share/icons/hicolor/${s}x${s}/apps/$APP.png"
  done
  refresh
  echo "Aurora removido de $PREFIX (seus dados em ~/.local/share/$APP foram mantidos)."
  exit 0
fi

install -Dm755 "$HERE/$APP" "$PREFIX/bin/$APP"
# Exec com caminho absoluto: funciona mesmo se ~/.local/bin não estiver no PATH.
desktop="$(mktemp)"
sed "s|^Exec=.*|Exec=$PREFIX/bin/$APP|" "$HERE/$APP.desktop" > "$desktop"
install -Dm644 "$desktop" "$PREFIX/share/applications/$APP.desktop"
rm -f "$desktop"
for s in $SIZES; do
  install -Dm644 "$HERE/icons/hicolor/${s}x${s}/apps/$APP.png" \
    "$PREFIX/share/icons/hicolor/${s}x${s}/apps/$APP.png"
done
install -Dm644 "$HERE/icons/hicolor/scalable/apps/$APP.svg" "$PREFIX/share/icons/hicolor/scalable/apps/$APP.svg"
refresh

echo "Aurora instalado em $PREFIX."
case ":$PATH:" in
  *":$PREFIX/bin:"*) ;;
  *) echo "Dica: adicione $PREFIX/bin ao PATH para abrir com o comando '$APP'." ;;
esac
