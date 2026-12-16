# Aurora 🎧

Player de música universal para **macOS, Windows e Linux**, feito em **Rust + [GPUI](https://www.gpui.rs/)** (o framework de UI do Zed), com renderização na GPU e interface moderna em vidro ("glassy").

![Músicas](docs/01-songs.png)

| Tocando agora (letra sincronizada + espectro) | Equalizador de 10 bandas |
|---|---|
| ![Tocando agora](docs/04-now-playing.png) | ![Equalizador](docs/07-equalizer.png) |
| **Álbuns** | **Menu de contexto** |
| ![Álbuns](docs/02-albums.png) | ![Menu](docs/08-menu.png) |

## Recursos

**Reprodução**
- MP3, FLAC, OGG/Vorbis, AAC/M4A, ALAC, WAV, AIFF, CAF, MKA (decodificação via Symphonia; Opus, WavPack, APE e Musepack ainda não)
- **Gapless de verdade** (a próxima faixa é preparada antes do fim da atual) e **crossfade** de 2 a 12 s, com opção de não fundir faixas do mesmo álbum
- **Normalização de volume** por faixa ou por álbum: usa tags ReplayGain e, sem elas, mede a loudness (EBU R128) em segundo plano
- Tocar/pausar, anterior/próxima (anterior volta ao início se passaram mais de 3 s), seek arrastável, volume com curva perceptual, mudo e roda do mouse
- Aleatório (mantém a faixa atual e restaura a ordem original), repetir desligado/tudo/uma
- Velocidade de 0,5× a 2×
- **Equalizador de 10 bandas** (biquads RBJ) com 13 presets, pré-amplificação e limitador suave anti-clipping
- Timer de sono (15 min a 2 h, ou ao fim da faixa)
- Retoma a última sessão (fila, faixa e posição)

**Biblioteca**
- Varredura de pastas em segundo plano, incremental (só relê arquivos alterados), com cache
- Leitura de tags: título, artista, álbum, artista do álbum, gênero, ano, faixa/disco, capa embutida ou `cover.jpg`/`folder.jpg` da pasta
- Visões: Músicas, Álbuns, Artistas, Gêneros, Favoritas, Recentes, Mais tocadas
- Busca instantânea sem acentos ("cancao" encontra "Canção"); Enter toca o primeiro resultado
- Ordenação por título, artista, álbum, reproduções e duração
- Arrastar e soltar pastas/arquivos na janela
- **Seleção múltipla** (⌘/Ctrl+clique, Shift+clique, ⌘/Ctrl+A, setas) e ações em lote
- **Letras e capas da internet** quando faltam (LRCLIB, iTunes, MusicBrainz/Cover Art Archive), com cache e opção para desligar

**Playlists e fila**
- Criar, renomear e excluir playlists, reordenar, salvar qualquer lista como playlist
- Importar/exportar **M3U/M3U8**
- Fila com "tocar em seguida", "adicionar à fila", remover e limpar próximas
- **Arrastar para reordenar** a fila e as playlists, e arrastar faixas para uma playlist da barra lateral
- Contador de reproduções e histórico

**Interface**
- Janela translúcida com desfoque (vibrancy no macOS, Mica no Windows 11)
- **Cor dinâmica**: a interface adota a cor da capa que está tocando, com transição suave
- Tela "Tocando agora" com capa grande, **letra sincronizada** (`.lrc` ao lado do arquivo ou letra embutida; clique num verso para pular até ele) e **visualizador de espectro** (FFT)
- Listas virtualizadas, que ficam leves mesmo com dezenas de milhares de faixas

**Transmissão e sistema**
- **Chromecast / Google Cast**: escolha o aparelho no botão de transmissão da barra do player (EQ, crossfade e normalização não se aplicam durante a transmissão; ALAC/AIFF/CAF/MKA não são suportados pelo Chromecast)
- Teclas de mídia e painel "Tocando agora" do SO: MPRemoteCommandCenter (macOS), SMTC (Windows), MPRIS (Linux)

## Atalhos

| Ação | Atalho (⌘ no macOS, Ctrl no Windows/Linux) |
|---|---|
| Tocar / pausar | `Espaço` |
| Voltar / avançar 5 s | `←` / `→` |
| Faixa anterior / próxima | `⌘←` / `⌘→` |
| Volume | `⌘↑` / `⌘↓` |
| Buscar | `⌘F` |
| Aleatório / repetir | `⌘S` / `⌘R` |
| Equalizador | `⌘E` |
| Favoritar faixa atual | `⌘L` |
| Biblioteca / Tocando agora / Fila | `⌘1` / `⌘2` / `⌘3` |
| Adicionar pasta | `⌘O` |
| Voltar / fechar painéis | `Esc` |

## Rodar e compilar

Pré-requisito: [Rust estável](https://rustup.rs).

```bash
cargo run --release
```

No **Linux**, instale antes as bibliotecas do sistema (Debian/Ubuntu):

```bash
sudo apt install libasound2-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libvulkan-dev libfontconfig-dev libfreetype-dev libx11-xcb-dev libxcb1-dev libdbus-1-dev pkg-config
```

### Validar o Linux sem uma máquina Linux

Com Docker (ou OrbStack), compila e roda os testes num Ubuntu 24.04 com as mesmas dependências do CI:

```bash
docker run --rm -v "$PWD":/src:ro -v aurora-linux-target:/target -v aurora-linux-cargo:/root/.cargo/registry \
  ubuntu:24.04 bash /src/scripts/linux-docker-build.sh
```

### Executáveis prontos (GitHub Actions)

O workflow [`.github/workflows/release.yml`](.github/workflows/release.yml) **não roda a cada commit**. Ele só é disparado:

- **manualmente**: aba *Actions* → *Executáveis* → *Run workflow* (os arquivos aparecem como *artifacts* da execução);
- **por tag de versão**: `git tag v0.1.0 && git push --tags` (os arquivos são anexados à Release).

Ele gera:
- `Aurora-macOS-universal.dmg`: `Aurora.app` universal (Apple Silicon + Intel), com assinatura ad-hoc — abra e arraste para Aplicativos
- `Aurora-Windows-x64.zip`: `Aurora.exe`
- `Aurora-Linux-x64.tar.gz`: binário + `.desktop`

> No macOS, como o app não é notarizado, abra-o pela primeira vez com *botão direito → Abrir*.

## Testes

```bash
cargo test                      # unidade (fila, DSP, letras, M3U…) + áudio real (volume zero)
# capturas de tela sem janela, usando uma biblioteca de exemplo:
AURORA_DATA_DIR=/caminho/dados AURORA_SCREENSHOT_DIR=docs cargo test --test screenshots
```

## Estrutura

```
src/
  audio.rs      motor de áudio (rodio/cpal + cadeia de DSP)
  dsp.rs        equalizador, ganho, limitador, analisador e espectro (FFT)
  library.rs    varredura, tags (lofty), capas, cor dominante, índices
  loudness.rs   medição EBU R128 e ganho de normalização
  online.rs     letras (LRCLIB) e capas (iTunes, MusicBrainz) da internet
  cast/         Chromecast: descoberta mDNS, protocolo CASTV2, servidor HTTP local
  queue.rs      fila, aleatório e repetição
  lyrics.rs     parser de LRC e letras embutidas
  media.rs      teclas de mídia / Now Playing do SO (souvlaki)
  state.rs      preferências, playlists, favoritos, estatísticas, M3U
  ui/           interface GPUI (barra lateral, páginas, player, overlays, tema)
```

Os dados ficam no diretório padrão de cada sistema (`~/Library/Application Support/aurora-player`, `%APPDATA%\aurora-player`, `~/.local/share/aurora-player`). Para usar outro diretório, defina `AURORA_DATA_DIR`.

## Licença

MIT. Ícones no estilo [Lucide](https://lucide.dev) (ISC).
