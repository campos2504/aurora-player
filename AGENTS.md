# Instruções para agentes

## Limpeza obrigatória de builds

Builds de Rust/Android ocupam dezenas de GB. Ao terminar qualquer tarefa, não deixe rastro:

- Rode `cargo clean` em todo diretório `target/` que você criou (incluindo `CARGO_TARGET_DIR` customizados e worktrees).
- Apague saídas de Gradle (`android/**/build`, `.gradle/`), `dist/`, DMGs, APKs e pacotes gerados localmente.
- Apague diretórios temporários de trabalho (capturas, bibliotecas de teste, logs) depois de reportar o resultado.
- Ao remover um worktree, remova também o `target/` dele.
- Use um único `CARGO_TARGET_DIR` por worktree (desktop e Android compartilham); não gere debug e release sem necessidade.
- Encerre processos que você iniciou (apps abertos, emuladores, daemons do Gradle) quando não forem mais usados.
- No relatório final, informe o espaço restante ocupado pelo que ficou (e por quê).
