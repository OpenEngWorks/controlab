# Arquitetura do Atualizador Nativo (`controlab-updater`)

## 1. Visão Geral dos Crates e Camadas

O atualizador foi estruturado como um crate dedicado do workspace — `crates/update-engine` (`controlab-updater`) — compartilhado pela interface nativa (`controlab-native`) e pelas ferramentas de distribuição (`xtask`), preservando o foco estritamente científico de `crates/control-engine`.

```mermaid
flowchart TD
    UI["controlab-native (overlays.rs / lib.rs)"] --> SVC["UpdateService (thread dedicada)"]
    SVC --> GH["github.rs (GitHub API + ETag + manifest feed)"]
    SVC --> DL["downloader.rs (streaming + SHA-256 + cancelamento)"]
    SVC --> INST["installer/ (Linux / Windows / Android)"]
    GH --> VER["version.rs (SemVer 2.0.0 + canal + versionCode)"]
    GH --> SEL["selector.rs (Plataforma + Arch + Formato)"]
    GH --> SEC["security.rs (Ed25519 ring + SHA-256 + URL allowlist)"]
    INST --> LIN["installer/linux.rs (pkexec DEB/RPM, AppImage helper)"]
    INST --> WIN["installer/windows.rs (NSIS /WAITPID /RELAUNCH)"]
    INST --> AND["installer/android.rs (trait AndroidInstallBridge)"]
    AND --> JNI["native/src/android/updater.rs (JNI)"]
    JNI --> JAVA["NativeApplication.java + UpdateInstallReceiver.java"]
    XTASK["xtask/src/release.rs"] --> MAN["manifest.rs + security.rs"]
```

## 2. Módulos de `crates/update-engine`

| Módulo | Responsabilidade |
|---|---|
| `version.rs` | Parsing e comparação completa **SemVer 2.0.0** (`semver`), filtro de pré-releases no canal estável (`Channel::Stable`), detecção de downgrade e fórmula monotônica de `versionCode` Android (`major * 1_000_000 + minor * 1_000 + patch`). |
| `platform.rs` | Detecção de `Platform`, `Arch` e `InstallFormat` (`LinuxDeb`, `LinuxRpm`, `LinuxAppImage`, `LinuxPortable`, `WindowsNsis`, `WindowsPortable`, `AndroidApk`). Usa `DetectionProbe` puro para testabilidade determinística. |
| `manifest.rs` | Esquema versionado `UpdateManifest` (`schema_version = 1`, `updates.json`), envelope de assinatura destacada `ManifestSignature` (`updates.json.sig`) e parser/gerador determinístico de `SHA256SUMS.txt`. |
| `security.rs` | Geração/assinatura/verificação **Ed25519** via `ring`, hashing **SHA-256** em streaming via `sha2`, allowlist de hosts/esquemas (`UrlPolicy`), sanitização de nomes de arquivo e `AuthenticityPolicy`. |
| `selector.rs` | Seleção determinística do artefato compatível a partir de `updates.json` ou de assets legados do GitHub Releases + `SHA256SUMS.txt`. |
| `github.rs` | Cliente HTTP/HTTPS (`ureq 3.5` + `rustls` + `webpki-roots`), cache condicional por `ETag` (`If-None-Match` / `304 Not Modified`), detecção de `X-RateLimit-Remaining` e `Retry-After`, categorização de erros (DNS, TLS, timeout, HTTP 403/404/429, offline) e validação de todos os saltos de redirecionamento. |
| `downloader.rs` | Download assíncrono em chunks de 64 KiB com progresso em tempo real, cancelamento via `Arc<AtomicBool>`, SHA-256 incremental, conferência exata de tamanho (`Content-Length` e manifesto), staging em `.part` com guarda RAII de limpeza e promoção atômica para `<cache>/verified/<versão>/<arquivo>`. |
| `state.rs` | Máquina de estados explícita (`UpdaterState`) com transições validadas (`can_transition_to`) e taxonomia de erros (`UpdateError`) com mensagens em PT-BR. |
| `installer/` | Execução nativa por plataforma: Linux (`pkexec` com `argv` direto sem shell + auxiliar nativo `--apply-appimage-update`), Windows (NSIS direto sem `cmd /C`), Android (trait `AndroidInstallBridge` desacoplada de JNI). |
| `service.rs` | Thread dedicada `controlab-updater` desacoplada do loop da GUI (`egui`), emitindo `UpdateEvent` e solicitando repintura (`ctx.request_repaint()`) sob demanda. |

## 3. Máquina de Estados

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Checking
    Checking --> UpToDate
    Checking --> Available
    Checking --> Failed
    Available --> Downloading
    Downloading --> Downloading: progresso
    Downloading --> Available: cancelado
    Downloading --> Verifying
    Downloading --> Failed
    Verifying --> ReadyToInstall
    Verifying --> Failed
    ReadyToInstall --> Installing: confirmação do usuário
    Installing --> Completed
    Installing --> ReadyToInstall: cancelamento do sistema
    Installing --> Failed
    UpToDate --> Checking
    Failed --> Checking
    Completed --> Checking
```

## 4. Detecção de Formato no Linux (Prioridade Explícita)

Para evitar que uma instalação AppImage ou portátil rodando em Ubuntu/Fedora baixe erroneamente um `.deb` ou `.rpm`, a detecção em `platform.rs` segue estritamente a ordem:

1. Variável `APPIMAGE` apontando para arquivo existente → `InstallFormat::LinuxAppImage` (preservando o caminho real canonizado da AppImage).
2. `rpm -qf --queryformat %{NAME} <current_exe>` retornando `controlab` → `InstallFormat::LinuxRpm`.
3. `dpkg-query -S <current_exe>` retornando `controlab:` → `InstallFormat::LinuxDeb`.
4. Caso contrário → `InstallFormat::LinuxPortable` (oferece AppImage verificada em modo manual sem alterar pacotes do sistema).

## 5. Substituição Segura de AppImage (Auxiliar Nativo em Rust)

O binário `controlab` reconhece a flag `--apply-appimage-update` no início de `native/src/main.rs`, antes de inicializar janela ou contexto OpenGL:

1. O aplicativo atual valida SHA-256 + Ed25519 da nova AppImage, ajusta permissão `0o755`, dispara a nova AppImage com `--apply-appimage-update --pid <pid> --target <antiga> --new <nova> --sha256 <hash> --relaunch` e encerra-se de forma controlada.
2. O auxiliar nativo aguarda o encerramento de `<pid>` (consultando `/proc/<pid>`), revalida o SHA-256 de `<nova>`, copia para um arquivo de staging no mesmo filesystem de `<antiga>`, ajusta `0o755`, revalida o SHA-256 pós-cópia, move `<antiga>` para `.bak`, promove staging para `<antiga>` atomicamente e reinicia `<antiga>`.
3. Em qualquer erro de cópia, verificação ou reinicialização, o backup `.bak` é restaurado automaticamente.

## 6. Integração com a Interface Gráfica e Preferências

- **Preferências persistidas** (`preferences.json`): `auto_check_updates` (padrão `true`), `last_update_check_unix` e `update_etag`.
- **Verificação automática ao iniciar**: dispara na thread `controlab-updater` somente quando decorridas pelo menos 24 horas (`AUTO_CHECK_INTERVAL_SECS = 86_400`) desde a última consulta bem-sucedida; nunca executa em modo captura (`CONTROLAB_SCREENSHOT`) ou testes headless.
- **Confirmação explícita**: antes de `DownloadAndInstall` ou `InstallReady`, um modal nativo pede confirmação e alerta se existirem scripts `.m` ou diagramas com alterações não salvas.

## 7. Dependências Adicionadas

Nenhuma dependência externa nova foi adicionada ao grafo do workspace — `controlab-updater` reutiliza crates já presentes e auditados no `Cargo.lock`: `ureq 3.5` (`rustls` + `webpki-roots`), `ring 0.17`, `sha2 0.10`, `semver 1.0`, `serde 1`, `serde_json 1`, `base64 0.23`, `hex 0.4` e `dirs 5`.
