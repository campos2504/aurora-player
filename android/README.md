# Aurora no Android

`android/build.sh --release [--install]` compila a `libaurora.so` (cargo-ndk) e gera o APK (Gradle).
A UI é o gpui-mobile (NativeActivity); o código Java do Aurora fica em
`gradle/app/src/main/java/dev/aurora/player/`.

## Biblioteca do aparelho (MediaStore)

No Android a biblioteca é a do próprio aparelho, não pastas escolhidas: `src/library_source/`
separa a fonte das faixas (`Source::Folders` no desktop, `Source::Device` no Android) e o resto
do app (modelo da biblioteca, índices, playback, cache) é o mesmo.

- Permissão: `READ_MEDIA_AUDIO` (Android 13+) ou `READ_EXTERNAL_STORAGE` (até o 12). Nada de
  `MANAGE_EXTERNAL_STORAGE`. Com a biblioteca vazia e sem permissão, a tela inicial explica o
  pedido antes do diálogo do sistema; negada com "não perguntar de novo", o botão abre os ajustes
  do app. A permissão também é relida ao voltar para o app e a cada segundo enquanto falta.
  Áudio não tem acesso parcial (o "selecionar fotos" do Android 14 vale só para imagens e vídeos).
- Lista: `AuroraLibrary.query` consulta `MediaStore.Audio` (`IS_MUSIC`, ou todo áudio menos
  toques/alarmes/notificações com "Incluir outros áudios") e devolve as colunas numa única string;
  `library_source::device` monta as faixas. Faixas que não mudaram (`DATE_MODIFIED`) vêm do cache;
  novas ou alteradas são lidas uma vez com o lofty (ReplayGain, arte embutida, coletânea, taxa e
  resolução não existem no MediaStore), e as colunas do MediaStore cobrem o que faltar.
- Arquivos: as faixas guardam o caminho real (`/storage/emulated/0/Music/…`), que o Android 11+
  abre via FUSE com a permissão de áudio (e o 10 com `requestLegacyExternalStorage`). Assim
  favoritos, playlists, contagens e a árvore de pastas funcionam como no desktop, e o motor
  (gapless, crossfade), a análise de loudness e o Chromecast leem com `File`. Se o caminho direto
  for negado, `library_source::open_file` pede ao Java o descritor do `content://` da faixa.
- Capas: arte embutida pelo lofty; sem ela, a imagem da pasta (`cover.jpg`, invisível só com a
  permissão de áudio) vem de `ContentResolver.loadThumbnail`.
- Atualização automática: um `ContentObserver` no MediaStore (no lugar do `notify`) avisa o Rust;
  depois de 2 s sem avisos, a lista é consultada de novo e comparada (novas, alteradas, apagadas e
  movidas — o id do MediaStore acompanha o arquivo).
- Ajustes: o card "Músicas do aparelho" mostra o acesso, filtra pastas de topo (`Music`,
  `Download`, `Android/media/<app>`…) e o tipo de áudio. Editar tags fica desligado (os arquivos
  são de outros apps; gravar exigiria um pedido de escrita do MediaStore por faixa).

## Reprodução em segundo plano e controles do sistema

O motor de áudio (Rust) roda no processo do app; o lado Java só mantém o processo vivo e fala
com o sistema.

- `src/media/android.rs` (crate principal): backend Android do `SystemMedia`, a mesma API do
  souvlaki no desktop. Rust → Java em uma thread própria (`aurora-media`), Java → Rust por
  `AuroraMedia.nativeCommand`, que só põe o comando num canal lido pelo tick da UI.
- `AuroraMedia`: ponte JNI; guarda o estado publicado pelo Rust (thread principal) e inicia o
  serviço na primeira reprodução.
- `AuroraPlaybackService`: `MediaSessionService` da media3 (serviço em primeiro plano do tipo
  `mediaPlayback`). Notificação, tela de bloqueio, fones/Bluetooth e entrar/sair do primeiro
  plano ficam com a media3.
- `RustPlayer`: `SimpleBasePlayer` que espelha o motor (a playlist da sessão tem só a faixa
  atual; próxima/anterior vão para a fila do Rust).
- `AuroraArtwork`: a capa vai para a sessão como bytes (`MediaMetadata.artworkData`, JPEG de até
  512 px, preparado numa thread própria e guardado num cache pequeno por arquivo). As capas ficam
  no armazenamento privado do app: um `file://` só abre dentro do processo, e a notificação, a
  tela de bloqueio, relógios e carros não teriam acesso. Com os bytes, a media3 decodifica no
  processo do app e entrega o bitmap à sessão do sistema, sem URI, `FileProvider` nem permissão
  concedida a cada pacote que lê a sessão. Faixa sem capa: a sessão fica sem arte (o sistema
  usa o ícone do app).
- `PlaybackGuard`: foco de áudio (pausa em chamadas e outros players, retoma depois de perdas
  temporárias, abaixa o volume quando outro app fala por cima), pausa ao desconectar o fone e
  wake lock parcial enquanto toca.
- `AuroraActivity`: "Voltar" na raiz manda o app para o fundo (a música continua); pede a
  permissão de notificações (Android 13+) na primeira reprodução.

Remover o app dos recentes destrói a Activity, e o gpui-mobile encerra o app Rust junto com
ela: o serviço é parado e o processo termina (a música para). Continuar tocando nesse caso
exige que o gpui-mobile sobreviva à destruição da Activity.
