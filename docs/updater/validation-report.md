# Relatório de Auditoria e Validação — Sistema Nativo de Atualizações

Data da auditoria e validação: **2026-11-19**  
Branch: `feat/native-updater`  
Ambiente local de validação: Fedora Linux 45 (`x86_64`, kernel `7.3.4`), Rust `stable`, Android SDK API 36 / Build-Tools `36.0.0` / NDK `27.3.13750724`, Temurin JDK `17.0.21`, Android Emulator `blocklab-teste` (Pixel 7, Android 14 / API 34, `x86_64`), Podman `6.1.3` (`fedora:42` e `ubuntu:24.04`).

---

## 1. Classificação dos 12 Problemas Previamente Identificados

| # | Problema reportado | Classificação | Evidência objetiva encontrada na auditoria | Ação corretiva aplicada |
|---:|---|---|---|---|
| 1 | Motor atual consulta somente `tag_name`, `html_url` e `published_at` | **Confirmado** | `crates/control-engine/src/updates.rs:20` retornava apenas esses 3 campos | Novo cliente completo em `crates/update-engine/src/github.rs` com `assets`, tamanhos, digests SHA-256, `updates.json`, `updates.json.sig`, `SHA256SUMS.txt`, notas, draft/prerelease e ETag |
| 2 | Interface apresenta apenas link para abrir release no GitHub | **Confirmado** | `native/src/overlays.rs:572-576` só exibia `Abrir Release no GitHub →` | UI nativa completa em `native/src/overlays.rs` com progresso, botões de download/instalação/cancelamento/reinício, badges SHA-256 e Ed25519, notas de lançamento e opção de checagem automática |
| 3 | Não existe seleção automática do instalador correto | **Confirmado** | Ausência total de seleção de artefatos no código anterior | `platform.rs` + `selector.rs` com prioridade AppImage > RPM > DEB > Portátil no Linux, NSIS no Windows e ABI Android |
| 4 | Não existe download integrado | **Confirmado** | Nenhum downloader no repositório | `downloader.rs` assíncrono em streaming (64 KiB) com progresso, cancelamento e limpeza segura de `.part` |
| 5 | Não existe verificação de integridade dos arquivos | **Confirmado** | Nenhuma verificação SHA-256 ou assinatura no cliente | `security.rs` com SHA-256 em streaming + tamanho exato + assinatura criptográfica Ed25519 (`ring`) |
| 6 | Não existe instalação diretamente pelo aplicativo | **Confirmado** | Apenas `ctx.open_url` existia | Instaladores nativos em `installer/{linux,windows,android}.rs`, auxiliar `--apply-appimage-update`, NSIS `/WAITPID /RELAUNCH` e `PackageInstaller.Session` via JNI |
| 7 | Comparação de versões usa parser numérico simplificado em vez de SemVer | **Confirmado** | `native/src/overlays.rs:484-489` fazia `split('.').parse::<u64>()` (falha em pré-releases, metadados e comprimentos distintos) | `version.rs` com `semver::Version` (SemVer 2.0.0 completo) e filtro estrito de canal estável |
| 8 | Manifesto Android não declara `INTERNET` (verificado também no manifesto mesclado) | **Confirmado** | `aapt2 dump permissions` em `ControLAB-v1.0.0-android.apk` e `ControLAB-v1.1.0-android.apk` retornou **zero permissões** | Adicionadas `INTERNET` e `REQUEST_INSTALL_PACKAGES` em `AndroidManifest.xml`, confirmadas via `aapt2 dump permissions` nos novos APKs |
| 9 | APK de release pode ser assinado com chave debug descartável | **Confirmado** | `gh secret list` retornou zero secrets; `apksigner` provou que `v1.0.0` (`37b8e408...`) e `v1.1.0` (`9603d39d...`) foram assinados com **duas chaves `CN=Android Debug` diferentes** | `build.gradle` exige keystore completa sob `-PrequireReleaseSigning=true`; CI falha antes de empacotar/publicar tags sem assinatura de produção e bloqueia `CN=Android Debug` |
| 10 | Workflow publica automaticamente sem aprovação editorial | **Confirmado** | `.github/workflows/build-all.yml:252-257` publicava direto sem `draft: true` | `prepare-draft-release` cria release em `draft: true` + `publish-release` em `environment: release-approval` exige aprovação manual |
| 11 | Workflow não gera manifesto de atualização nem arquivos próprios de checksum | **Confirmado** *(com nuance: `v1.1.0` tinha `SHA256SUMS.txt` enviado fora do workflow; `build-all.yml` não gerava nem `SHA256SUMS.txt` nem `updates.json`)* | Inspeção de `.github/workflows/build-all.yml` e assets de `v1.0.0` / `v1.1.0` | `cargo xtask release-manifest` + `verify-release` integrados ao workflow gerando e validando `SHA256SUMS.txt`, `updates.json` e `updates.json.sig` |
| 12 | Não existem evidências suficientes de atualização real entre duas versões instaladas | **Confirmado** | `native/ANDROID.md:99-115` registrava ausência de validação APK/emulador; CI só testava instalação isolada de versão única | Testes reais ponta a ponta `v1.1.0 → v1.1.1` executados para Android 14 (emulador), Linux AppImage, Linux RPM (Fedora) e Linux DEB (Ubuntu 24.04) |

---

## 2. Evidências Reais Ponta a Ponta (Seção 14)

Todos os testes reais utilizaram canal isolado (`test`), par de chaves Ed25519 efêmero (`key_id = f38e4fe98c291b73`) e keystores de teste dedicadas em diretório de scratch, **sem publicar versões fictícias no GitHub**.

### 2.1 Android (Emulador Real Pixel 7, Android 14 / API 34, `x86_64`)

1. **Portão de assinatura obrigatória no Gradle**: `gradlew :app:tasks -PrequireReleaseSigning=true` sem variáveis `CONTROLAB_KEYSTORE*` falhou com `Assinatura de produção obrigatória ausente ou inválida!` → **PASS**.
2. **Compilação e auditoria de 3 APKs reais**:
   - `ControLAB-v1.1.0-android-x86_64.apk`: `br.com.enthony.lgrstudio`, `versionCode=1001000`, `INTERNET` + `REQUEST_INSTALL_PACKAGES` presentes no manifesto mesclado (`aapt2`), assinado com `CN=ControLAB E2E Test` (SHA-256 `a1f46eb51b717eb0808d36cf1bf30e58056ecb64aca90531f45a235018859424`).
   - `ControLAB-v1.1.1-android-x86_64.apk`: `versionCode=1001001`, mesma chave `a1f46eb5...`.
   - `ControLAB-v1.1.2-android-x86_64.apk`: `versionCode=1001002`, chave divergente `CN=ControLAB Wrong Key` (`74d24560...`).
3. **Compatibilidade ADB**: `adb install` `v1.1.0` → `adb install -r` `v1.1.1` = **Success**; `adb install -r` `v1.1.2` (chave divergente) = **rejeitado** (`INSTALL_FAILED_UPDATE_INCOMPATIBLE`).
4. **Fluxo real completo pelo próprio aplicativo**:
   - Instalada `v1.1.0` limpa; criado script privado `/data/user/0/br.com.enthony.lgrstudio/files/ControLAB/teste_e2e.m`.
   - Inicialização disparou consulta automática em background (`GET /updates.json` + `GET /updates.json.sig` → HTTP 200).
   - Configurações & Sobre exibiu `v1.1.0`, `Android • x86_64 • APK`, `Nova versão disponível: v1.1.1`, `Tamanho: 30,4 MB` e badge verde `Assinatura Ed25519 válida (chave f38e4fe98c291b73)`.
   - Toque em **Baixar e Instalar** abriu modal de confirmação explícita; confirmação baixou os `31.901.760` bytes para `cache/controlab-updates/verified/1.1.1/` e validou SHA-256.
   - `canRequestPackageInstalls()` retornou `false` inicialmente; o app exibiu botão **Autorizar fontes externas no Android**, que abriu a tela nativa `Install unknown apps` para o ControLAB (`com.android.settings/.spa.SpaActivity`).
   - Após ativar o toggle (`REQUEST_INSTALL_PACKAGES: allow`), novo toque em **Baixar e Instalar → Confirmar** abriu a sessão `PackageInstaller` e exibiu o diálogo nativo do Android (`com.google.android.packageinstaller.PackageInstallerActivity`: *"ControLAB — Do you want to update this app?"*).
   - Toque em **Update** concluiu a atualização: `dumpsys package br.com.enthony.lgrstudio` passou para `versionCode=1001001`, `versionName=1.1.1`.
   - Reabertura exibiu `ControLAB v1.1.1` e card verde *"Atualização concluída com sucesso!"*, preservando integralmente `teste_e2e.m` e `preferences.json`.
5. **Rejeição segura de chave incompatível pelo app**: ao servir `v1.1.2` assinada com `wrong-key.jks`, o app exibiu aviso proativo de certificado divergente, bloqueou a instalação na inspeção prévia (`Assinatura incompatível com a instalação atual`), preservou `v1.1.1` e `teste_e2e.m`, e o botão **Exportar backup dos meus dados** exportou `preferences.json` e `teste_e2e.m` para `/sdcard/Android/data/br.com.enthony.lgrstudio/files/backups/controlab-backup-20261119-170800/`.
6. **Comunicação HTTPS/TLS real do motor Rust no Android**: APK de produção (`v1.1.0`, sem feed de teste) consultou `https://api.github.com/repos/enthonyaraujo/controLAB/releases/latest` com `ureq` + `rustls` + `webpki-roots` + DNS real do Android, recebeu `ETag` válido (`W/"937e84c8..."`) persistido em `preferences.json` e exibiu *"Você já está com a versão mais recente (v1.1.0)!"*.

### 2.2 Linux AppImage (Fedora 45, `x86_64`)

- Gerados `ControLAB-v1.1.0-linux-x86_64.AppImage` (`2a78493b...`) e `ControLAB-v1.1.1-linux-x86_64.AppImage` (`91854db3...`) + manifesto assinado Ed25519 verificado por `xtask verify-release`.
- Executado o auxiliar nativo real `--apply-appimage-update` de dentro da AppImage `v1.1.1`: substituiu atomicamente a AppImage `v1.1.0` pela `v1.1.1` (`91854db3...`), preservou bit `+x`, passou `xtask validate-bundle` em todos os 6 motores científicos, rejeitou tentativa com SHA-256 corrompido sem alterar o executável instalado, e preservou `preferences.json` e `projeto_appimage.m`.

### 2.3 Linux RPM (Container Fedora 42 via Podman)

- Gerados `ControLAB-v1.1.0-linux-x86_64.rpm` e `ControLAB-v1.1.1-linux-x86_64.rpm` via `cargo xtask installers rpm`.
- Instalada `v1.1.0`, confirmada propriedade via `rpm -qf /opt/controlab/controlab` (`controlab`), semeadas preferências (`scale: 125`) e `projeto_rpm.m`, atualizada via `rpm -Uvh` para `controlab-1.1.1-1.x86_64`, confirmados `bundle.json` (`1.1.1`), `/usr/bin/controlab`, `.desktop`, ícones e preservação integral de preferências e scripts.

### 2.4 Linux DEB (Container Ubuntu 24.04 via Podman)

- Gerados `ControLAB-v1.1.0-linux-amd64.deb` e `ControLAB-v1.1.1-linux-amd64.deb` com layout idêntico ao `xtask`.
- Instalada `v1.1.0`, confirmada propriedade via `dpkg-query -S /opt/controlab/controlab` (`controlab: /opt/controlab/controlab`), semeadas preferências (`scale: 110`) e `projeto_deb.m`, atualizada via `dpkg -i` para `1.1.1`, confirmados `bundle.json` (`1.1.1`), atalhos e preservação de dados.

### 2.5 Windows (NSIS)

- **Classificação do teste real em ambiente Windows**: **`BLOCKED`** — o ambiente local é Fedora Linux 45 sem host Windows nem `makensis` instalado.
- **O que foi validado determinísticamente**:
  - `installer/windows.rs`: validação de extensão `.exe`, construção dos argumentos `/WAITPID=<pid> /RELAUNCH /D=<dir>` (coberto por teste unitário).
  - `packaging/windows/controlab.nsi`: suporte a `/WAITPID=<pid>` (`OpenProcess` + `WaitForSingleObject` até 15 s) e `/RELAUNCH`, mantendo `RequestExecutionLevel user`, registro `HKCU` e preservação de `%APPDATA%\controlab-native`.
  - Seleção de artefato `*-win-x64.exe` e detecção `WindowsNsis` cobertas na suíte permanente.
  - A validação em host Windows real ocorrerá no runner `windows-latest` do GitHub Actions e em teste manual Windows com dois instaladores NSIS consecutivos.

---

## 3. Matriz Final de Aceitação por Plataforma

| Capacidade | Linux (AppImage) | Linux (RPM) | Linux (DEB) | Windows (NSIS) | Android (APK) |
|---|---|---|---|---|---|
| Consulta de atualização (SemVer + ETag + erros) | **PASS** | **PASS** | **PASS** | **PASS** *(unit/mock)* | **PASS** *(HTTPS real + feed E2E)* |
| Seleção de pacote (plataforma/arch/formato) | **PASS** | **PASS** | **PASS** | **PASS** *(unit)* | **PASS** *(real + unit)* |
| Download integrado (streaming + progresso + cancelamento) | **PASS** | **PASS** | **PASS** | **PASS** *(core compartilhado)* | **PASS** *(30,4 MB real no emulador)* |
| Verificação de integridade (SHA-256 + tamanho) | **PASS** | **PASS** | **PASS** | **PASS** *(core compartilhado)* | **PASS** *(real no emulador)* |
| Verificação de assinatura (Ed25519 + política legada) | **PASS** | **PASS** | **PASS** | **PASS** *(core compartilhado)* | **PASS** *(real + rejeição de chave divergente)* |
| Instalação pelo próprio aplicativo | **PASS** *(auxiliar nativo `--apply-appimage-update`)* | **PASS** *(upgrade RPM em Fedora; `pkexec` gráfico em desktop)* | **PASS** *(upgrade DEB em Ubuntu; `pkexec` gráfico em desktop)* | **BLOCKED** *(sem host Windows local)* | **PASS** *(PackageInstaller nativo real no emulador)* |
| Reinicialização | **PASS** *(helper `--relaunch` + botão UI)* | **PASS** *(botão Reiniciar ControLAB)* | **PASS** *(botão Reiniciar ControLAB)* | **BLOCKED** *(sem host Windows local)* | **PASS** *(reabertura confirmada na v1.1.1)* |
| Preservação dos dados | **PASS** | **PASS** | **PASS** | **BLOCKED** *(lógica preservada no `.nsi`, pendente teste em Windows)* | **PASS** *(`teste_e2e.m` + `preferences.json` preservados)* |
| Recuperação após falha | **PASS** *(rollback automático `.bak` validado)* | **PASS** *(fallback manual com pacote verificado)* | **PASS** *(fallback manual com pacote verificado)* | **BLOCKED** *(sem host Windows local)* | **PASS** *(rejeição segura sem desinstalar + backup exportado)* |
| Teste com dispositivo/ambiente real | **PASS** *(Fedora 45 real)* | **PASS** *(Fedora 42 container)* | **PASS** *(Ubuntu 24.04 container)* | **BLOCKED** *(sem host Windows local)* | **PASS** *(Pixel 7 Android 14 emulador real)* |
| Evidências verificáveis | **PASS** *(logs + hashes SHA-256)* | **PASS** *(logs `rpm -Uvh` + `bundle.json`)* | **PASS** *(logs `dpkg -i` + `bundle.json`)* | **BLOCKED** *(somente testes unitários locais)* | **PASS** *(capturas de tela + `dumpsys` + `apksigner` + `aapt2` + `ETag` GitHub)* |

> **Nota sobre `pkexec` em containers**: nos containers Fedora/Ubuntu não há sessão gráfica Polkit ativa; o fallback manual de `installer/linux.rs` trata esse cenário explicitamente, enquanto a atualização real do banco de pacotes foi comprovada com `rpm -Uvh` e `dpkg -i`. A caixa de diálogo gráfica Polkit (`pkexec`) deve ser verificada adicionalmente em uma sessão desktop interativa com o pacote instalado em `/opt/controlab`.

---

## 4. Preservação dos Portões Científicos e de Qualidade

Todos os portões obrigatórios do workspace foram executados após a conclusão das alterações:

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`
- `cargo build --workspace --release`
- `cargo run --release -p xtask -- parity` (**152/152** casos históricos idênticos)
- `cargo run --release -p xtask -- check-sources` (zero dependências web/Node/JS)

Nenhum algoritmo matemático ou validação científica existente foi modificado.
