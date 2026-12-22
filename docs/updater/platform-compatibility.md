# Compatibilidade por Plataforma e Formatos de Instalação

## 1. Matriz de Formatos Suportados

| Plataforma | Arquitetura | Formato Detectado | Artefato Selecionado | Mecanismo de Instalação | Preservação de Dados |
|---|---|---|---|---|---|
| **Linux** | `x86_64` / `aarch64` | `LinuxDeb` (`dpkg-query -S`) | `*-linux-amd64.deb` / `*-linux-arm64.deb` | `pkexec apt-get install -y -- <deb>` (fallback `dpkg -i`, ou fallback manual verificado se sem Polkit) | Preferências em `~/.config/controlab-native/`, scripts `.m` do usuário, `/opt/controlab`, `/usr/bin/controlab`, `.desktop` e ícones |
| **Linux** | `x86_64` / `aarch64` | `LinuxRpm` (`rpm -qf`) | `*-linux-x86_64.rpm` / `*-linux-aarch64.rpm` | `pkexec dnf install -y -- <rpm>` (fallback `zypper` / `rpm -Uvh`, ou fallback manual verificado) | Preferências em `~/.config/controlab-native/`, scripts `.m` do usuário, `/opt/controlab`, `/usr/bin/controlab`, `.desktop` e ícones |
| **Linux** | `x86_64` / `aarch64` | `LinuxAppImage` (`APPIMAGE` env) | `*-linux-x86_64.AppImage` / `*-linux-aarch64.AppImage` | Auxiliar nativo Rust `--apply-appimage-update` (espera PID, staging no mesmo filesystem, backup `.bak`, SHA-256, rename atômico, reinício e rollback automático em falha) | Preferências em `~/.config/controlab-native/` e scripts `.m` preservados; AppImage anterior protegida por backup até sucesso |
| **Linux** | `x86_64` / `aarch64` | `LinuxPortable` (`cargo run` / tarball) | `*-linux-<arch>.AppImage` | Download + verificação SHA-256 + Ed25519 + entrega em fallback manual com permissão `+x` (nunca sobrescreve sistema) | Totalmente preservado |
| **Windows** | `x86_64` (`x64`) | `WindowsNsis` / `WindowsPortable` | `*-win-x64.exe` | Execução direta do instalador NSIS verificado com `/S /WAITPID=<pid> /RELAUNCH /D=<dir>` na instalação reconhecida ou com assistente interativo em versões portáteis (respeita UAC, nunca usa `cmd /C`) | Preferências em `%APPDATA%\controlab-native\`, scripts `.m`, diretório de instalação no registro HKCU e atalhos |
| **Android** | `arm64-v8a` / `x86_64` | `AndroidApk` | `*-android.apk` / `*-android-<abi>.apk` (conforme `android_abis` do manifesto) | `PackageInstaller.Session` via JNI (`NativeApplication` + `UpdateInstallReceiver`), checando `canRequestPackageInstalls()`, `applicationId`, `versionCode`, ABI e certificado antes do commit | Dados privados em `getFilesDir()` (`config/preferences.json`, `ControLAB/*.m`, `diagrams/`) preservados pelo Android em upgrades com mesma assinatura |

## 2. Regras de Segurança e Limitações Conhecidas

A verificação ao iniciar apenas informa se há uma versão nova. **Baixar e Instalar** exige confirmação, scripts e diagramas salvos e um manifesto assinado por uma chave confiável. O aplicativo pausa a edição durante a instalação. Quando o gerenciador DEB ou RPM conclui a troca, o aplicativo reinicia pelo caminho registrado antes da atualização. No Windows e na AppImage, o auxiliar aguarda o encerramento da instância anterior. Se a espera expirar, ele interrompe a troca.

- **Linux (sessões headless / sem agente Polkit)**: quando `pkexec` ou o agente de autenticação gráfica não está disponível (ex.: sessão SSH ou container), o ControLAB não falha silenciosamente nem pede senha em formulário próprio — entrega o caminho exato do `.deb`/`.rpm` já verificado com o comando `sudo apt install` ou `sudo dnf install`.
- **Linux (AppImage em diretório somente leitura)**: se o usuário armazenar a AppImage em pasta sem permissão de escrita, o atualizador informa o bloqueio e disponibiliza a nova AppImage já verificada e executável no cache.
- **Linux (glibc mínima)**: pacotes Linux oficiais compilados em `ubuntu-24.04` exigem `glibc >= 2.39`.
- **Windows (Authenticode)**: binários Windows atualmente não são assinados com Authenticode (`authenticode_signed: false`), portanto o Windows SmartScreen pode exibir aviso até que um certificado Code Signing seja configurado.
- **Android (instalações legadas `v1.0.0` e `v1.1.0`)**: assinadas com chaves debug descartáveis diferentes entre si; exigem exportação de backup e desinstalação manual antes de migrar para a primeira release assinada com chave de produção persistente (detalhes em [`android-signing.md`](android-signing.md)).
- **Android (arquitetura oficial em CI)**: o workflow CI compila oficialmente `arm64-v8a` (dispositivos Android modernos). Emuladores `x86_64` requerem build com `-PnativeAbis=x86_64` ou `-PnativeAbis=arm64-v8a,x86_64`.
- **macOS**: atualmente não há empacotador oficial macOS; o sistema informa indisponibilidade de pacote compatível sem falhar.
