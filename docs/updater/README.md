# Sistema Nativo de Atualizações do ControLAB

Documentação técnica oficial do sistema multiplataforma de consulta, verificação criptográfica, download e instalação nativa de atualizações do **ControLAB** para **Linux** (DEB, RPM e AppImage), **Windows** (NSIS) e **Android** (APK + `PackageInstaller`).

## Índice

- [`architecture.md`](architecture.md) — Arquitetura modular em Rust (`crates/update-engine`), máquina de estados, detecção de ambiente, seleção determinística de artefatos e integração com a GUI (`egui/eframe`) e JNI Android.
- [`security.md`](security.md) — Modelo de ameaças, integridade SHA-256, assinatura digital Ed25519 (`updates.json` + `updates.json.sig`), política de URLs/redirecionamentos, política de compatibilidade com releases legadas, recuperação e rotação de chaves.
- [`android-signing.md`](android-signing.md) — Auditoria forense das releases anteriores (`v1.0.0` e `v1.1.0`), permissões (`INTERNET` e `REQUEST_INSTALL_PACKAGES`), fórmula monotônica de `versionCode`, obrigatoriedade de assinatura de produção e procedimento seguro de migração/backup para instalações antigas.
- [`release-process.md`](release-process.md) — Fluxo seguro de release no GitHub Actions (`.github/workflows/build-all.yml`), comandos `xtask`, criação de rascunho (`draft: true`), atestação de proveniência, aprovação manual e checklist de secrets/variáveis pendentes.
- [`platform-compatibility.md`](platform-compatibility.md) — Formatos de instalação suportados, detecção de runtime, estratégias de instalação, preservação de dados e limitações conhecidas por plataforma.
- [`validation-report.md`](validation-report.md) — Diagnóstico auditado dos 12 problemas prévios, evidências dos testes automatizados, evidências dos testes reais ponta a ponta (`v1.1.0 → v1.1.1`) em Linux e Android 14, matriz final de aceitação (`PASS`/`FAIL`/`BLOCKED`/`UNSUPPORTED`) e portões científicos preservados.

## Princípios de Projeto

1. **100% Rust nativo no núcleo** (`crates/update-engine` com `#![forbid(unsafe_code)]`), sem Python, Node.js, Electron ou WebView.
2. **Thread dedicada não bloqueante**: consultas HTTP, downloads em streaming e verificação criptográfica nunca travam a interface gráfica nem disputam a fila do motor científico.
3. **Integridade ≠ Autenticidade**: um checksum SHA-256 isolado não autoriza instalação automática. A instalação automática exige manifesto assinado com Ed25519 (`updates.json.sig`) verificado por chave pública embarcada, além de conferência SHA-256 + tamanho exato + allowlist de domínios oficiais HTTPS.
4. **Confirmação explícita e respeito ao sistema**: o ControLAB nunca instala atualizações silenciosamente sem confirmação do usuário, nunca executa a GUI como `root`, nunca coleta senhas administrativas em formulários próprios e nunca tenta contornar Polkit, UAC ou `PackageInstaller`.
