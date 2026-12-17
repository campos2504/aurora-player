# Aurora no Android

`android/build.sh --release [--install]` compila a `libaurora.so` (cargo-ndk) e gera o APK (Gradle).
A UI é o gpui-mobile pela entrada "host-driven" (ver abaixo); o código Java do Aurora fica em
`gradle/app/src/main/java/dev/aurora/player/`.

## Activity e ciclo de vida do processo

O gpui roda pela entrada host-driven do gpui-mobile (`gpui_mobile::android::host`), não pela
NativeActivity: uma thread `gpui-main`, criada na primeira abertura e viva enquanto o processo
viver, é dona da `Platform`, do `App` e da janela. A `AuroraActivity` é uma Activity comum com
uma `SurfaceView`; ela só empresta a superfície e repassa toque, teclas, teclado virtual
(`AuroraInput`, adaptado do `GpuiInputActivity`) e áreas seguras (`android/src/lib.rs`).

Na NativeActivity, cada Activity ganha uma thread nativa nova e o `onDestroy` espera o
`android_main` terminar; o gpui não pode ser recriado em outra thread ("must construct App on
main thread"), então destruir a Activity encerrava o app. Na entrada host-driven, destruir a
Activity só devolve a superfície (`term_window` mantém o renderer), e uma Activity nova entrega
outra superfície à mesma janela: a biblioteca, a fila, o motor de áudio e a sessão de mídia
continuam os mesmos, sem duplicar nada nem mudar o desktop.

- Tirar o app dos recentes tocando: a música continua com a notificação e a tela de bloqueio
  (próxima/anterior/busca, avanço pela fila). Abrir pelo inicializador ou tocar na notificação
  cria uma Activity nova, que mostra a faixa, a posição e a fila de agora.
- Sem tela e sem reprodução (tirado dos recentes pausado, fila no fim, "parar", notificação
  dispensada ou serviço parado pelo sistema depois de um tempo pausado): `AuroraMedia.quitProcess`
  pede ao Rust para salvar o estado (`nativeQuit`, os `on_app_quit` do gpui), para o serviço e
  encerra o processo. A próxima abertura começa do zero, como antes.
- "Voltar" na raiz manda a tarefa para o fundo (o Rust decide; sem nada para fechar chama
  `AuroraActivity.moveToBack`).
- Limitações: a árvore de acessibilidade (AccessKit) é ligada à `SurfaceView` da primeira
  Activity, quando a janela abre; depois de reabrir, o leitor de tela pode não enxergar a
  interface até uma abertura limpa. Sem o `AndroidApp`, o gpui-mobile não
  carrega a fonte de emoji embutida nem acompanha o modo escuro do sistema (o Aurora não usa
  nenhum dos dois).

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
- `AuroraActivity`: pede a permissão de notificações (Android 13+) na primeira reprodução.
