#!/usr/bin/env python3
"""Adiciona o Aurora ao README do tap (campos2504/homebrew-tap), se ainda não estiver lá.

Uso: update-tap-readme.py <README.md>. Idempotente: não muda nada se já houver "aurora-player".
"""

import sys

ROW = (
    "| [aurora-player](https://github.com/campos2504/aurora-player) (cask on macOS) "
    "| Aurora: universal, modern and glassy music player built with Rust and GPUI |"
)
COMMANDS = [
    "# Aurora: Homebrew requires trusting third-party taps first (brew trust)",
    "brew trust --cask campos2504/tap/aurora-player && brew install --cask campos2504/tap/aurora-player  # macOS",
    "brew trust --formula campos2504/tap/aurora-player && brew install campos2504/tap/aurora-player      # Linux",
]


def main(path: str) -> None:
    with open(path, encoding="utf-8") as f:
        text = f.read()
    if "aurora-player" in text:
        return
    lines = text.rstrip("\n").split("\n")
    lines = [line.replace("Homebrew formulae by", "Homebrew formulae and casks by") for line in lines]

    # Comandos no fim do primeiro bloco ```sh.
    try:
        start = next(i for i, line in enumerate(lines) if line.startswith("```sh"))
        end = next(i for i in range(start + 1, len(lines)) if lines[i].startswith("```"))
        lines[end:end] = COMMANDS
    except StopIteration:
        lines += ["", "```sh", *COMMANDS, "```"]

    # Linha nova no fim da (primeira) tabela.
    table = [i for i, line in enumerate(lines) if line.startswith("|")]
    if table:
        last = table[0]
        while last + 1 < len(lines) and lines[last + 1].startswith("|"):
            last += 1
        lines.insert(last + 1, ROW)
    else:
        lines += ["", "| Formula | Description |", "| --- | --- |", ROW]

    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main(sys.argv[1])
