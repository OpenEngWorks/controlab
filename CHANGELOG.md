# Changelog — ControLAB

Todas as mudanças relevantes e lançamentos da suíte ControLAB são documentados neste arquivo.
O formato é baseado em [Keep a Changelog](https://keepachangelog.com/pt-BR/1.0.0/) e este projeto segue [Versionamento Semântico](https://semver.org/lang/pt-BR/).

## [Unreleased]

### Added

- Sistema nativo multiplataforma de atualizações seguras em `crates/update-engine` (`controlab-updater`, 100% Rust sem `unsafe`): comparação completa SemVer 2.0.0, filtro de canal estável, detecção de plataforma/arquitetura/formato (DEB, RPM, AppImage, NSIS e APK), cliente GitHub Releases com ETag/cache, tratamento de erros HTTP/rede/TLS/limite de taxa e validação de redirecionamentos.
- Manifesto de atualização versionado (`updates.json`), arquivo `SHA256SUMS.txt` e assinatura criptográfica destacada Ed25519 (`updates.json.sig`) com verificação por chave pública embarcada e bloqueio de instalação automática para releases legadas ou não assinadas.
- Download assíncrono em streaming com progresso, cancelamento, SHA-256 incremental e limpeza segura de arquivos temporários, além de instaladores nativos para Linux (DEB/RPM via `pkexec` sem shell + auxiliar nativo `--apply-appimage-update` com backup/rollback), Windows (NSIS com `/WAITPID` e `/RELAUNCH` preservando UAC) e Android (`PackageInstaller.Session` + `UpdateInstallReceiver` via JNI + exportação de backup de dados privados).
- Seção aprimorada **Atualizações do Aplicativo** em **Configurações & Sobre** (desktop e layout compacto Android) com notas de lançamento, progresso, cancelamento, badges de integridade/assinatura, confirmação explícita antes de instalar, verificação automática configurável e reinicialização.
- Comandos `cargo xtask updater-keygen`, `release-manifest` e `verify-release`, além de suíte determinística de testes com servidor HTTP local (`crates/update-engine/tests/updater_suite.rs`) e testes headless de UI (`native/src/ui_tests.rs`).
- Documentação completa em `docs/updater/` (`README.md`, `architecture.md`, `security.md`, `android-signing.md`, `release-process.md`, `platform-compatibility.md`, `validation-report.md`).

### Changed

- Workflow `.github/workflows/build-all.yml` endurecido com validação de tag SemVer, bloqueio contra sobrescrita de releases publicadas, exigência de keystore de produção Android em tags com auditoria `aapt2`/`apksigner`, geração e verificação independente de `SHA256SUMS.txt` + `updates.json` + `updates.json.sig`, atestação de proveniência SLSA, criação de release em rascunho (`draft: true`) e publicação mediante aprovação manual.
- Fórmula do `versionCode` Android atualizada em `native/android/app/build.gradle` para `major * 1_000_000 + minor * 1_000 + patch` (monotônica e livre de colisões).

### Fixed

- Corrigida a ausência das permissões `android.permission.INTERNET` e `android.permission.REQUEST_INSTALL_PACKAGES` no manifesto Android (`native/android/app/src/main/AndroidManifest.xml`), validada no manifesto mesclado do APK final e em comunicação HTTPS real no Android 14.
- Substituído o parser numérico simplificado de versões na interface por comparação SemVer 2.0.0 completa.

## [1.1.0] - 2026-11-19

Integração da validação científica, numérica, funcional, visual e de desempenho do motor nativo em Rust e da síntese de controladores orientada por restrições ([PR #1](https://github.com/enthonyaraujo/controLAB/pull/1)).

### Added

- Suíte permanente de validação acadêmica e conformidade científica em Rust (`academic_lgr_validation`, `academic_controllers_validation`, `academic_requirements_compliance`, `blocklab-core/tests/academic_diagrams` e `mscript/tests/academic_validation`), sem dependência de Python ou MATLAB em tempo de execução.
- Motor genérico de verificação e síntese por restrições em `crates/control-engine/src/controller_synthesis.rs` com modos `temporal_refined` e `auto_simplest` (seleção automática `P -> PI -> PD -> Lead -> PID`) e parametrização canônica de ganhos PID.
- Semântica explícita para restrições de coeficiente de amortecimento (`DampingSpec::{Equal, AtLeast, DidacticEstimate}`), frequência natural (`NaturalFreqSpec::{Equal, AtLeast, OptionalEstimate}`), tempo de acomodação (`AtMost` / `Equal` com tolerância padrão uniforme de `±2%`, piso `0,02 s`) e dominância modal (identificação do polo/par de referência e razão de resíduos de Heaviside).
- Classificação explícita de viabilidade (`Feasible`, `ProvenInfeasible`, `NotFoundWithinSearchBounds`) com provas algébricas de inviabilidade e diagnóstico de estruturas alternativas.
- Painel de conformidade na interface nativa (`controlab-native`) com banner de status global (`CONFORME`, `CONFORME COM ALERTAS`, `NÃO CONFORME`), comparação `Solicitado × Teórico × Medido × Diferença`, marcações `[OBRIGATÓRIA]` vs `[ESTIMATIVA OPCIONAL]`, referência modal, motivos de não conformidade e advertências técnicas.
- Documentação científica pública de validação, matriz de 42 configurações auditadas, referências independentes reproduzíveis do MATLAB R2022b e resultados consolidados de benchmarks em `docs/validation/` e `docs/validation/references/`.

### Changed

- Aprimorado o módulo `controllers` para distinguir projeto clássico por alocação de polos via LGR (`lgr_classic`) da síntese por restrições temporais/modais, preservando integralmente o contrato legado de paridade (152/152 casos).
- Aprimorada a verificação de estabilidade para avaliar o polinômio característico não reduzido antes de qualquer simplificação, detectando instabilidade interna por cancelamento polo-zero no SPD ou eixo imaginário.
- Integrada a verificação automática de paridade congelada (`cargo run --locked --release -p xtask -- parity`) ao workflow de CI em `.github/workflows/build-all.yml`.

### Fixed

- Corrigidas regressões de formatação (`rustfmt`) e de paridade congelada em `crates/control-engine/src/controllers.rs` nos casos `controller_test_q5_pid_by_root_locus_0` e `controller_test_q5_pid_custom_pi_zero_0`, restaurando 152/152 casos aprovados.
- Corrigida a classificação indevida de controladores numericamente exatos como bem-sucedidos na GUI quando a resposta temporal real ou o amortecimento violam especificações obrigatórias.
- Corrigida a conversão implícita de igualdades de amortecimento ($\xi$) em desigualdades de sobressinal ($M_p$) durante o refinamento numérico.

## [1.0.0] - 2026-10-30

- Versão inicial nativa Rust unificada do ControLAB (Linux, Windows e Android).
- Suíte completa de Engenharia de Controle: Lugar das Raízes (LGR), Critério de Routh-Hurwitz, Resposta no Tempo, Resposta em Frequência (Bode/Nyquist), Projeto de Controladores, Espaço de Estados e Diagrama de Blocos.
- Interpretador de scripts `.m` e Command Window integrados.
