# Assinatura Android, Permissões e Migração de Instalações Anteriores

## 1. Auditoria Forense dos APKs Anteriormente Publicados

Durante a auditoria obrigatória, os dois APKs oficiais publicados no GitHub Releases (`v1.0.0` e `v1.1.0`) foram baixados e inspecionados com `aapt2` e `apksigner` (Android Build-Tools `36.0.0`).

| Release | `applicationId` | `versionCode` | `versionName` | Permissões no manifesto final | Signatário (`apksigner`) | SHA-256 do Certificado |
|---|---|---:|---|---|---|---|
| `v1.0.0` | `br.com.enthony.lgrstudio` | `10000` | `1.0.0` | **Nenhuma** (sem `INTERNET`, sem `REQUEST_INSTALL_PACKAGES`) | `C=US, O=Android, CN=Android Debug` (RSA 2048, v2) | `37b8e40848e30ad194f83b874961b3ac551324f11a3ca1ae1a5e9eb3d24dbc00` |
| `v1.1.0` | `br.com.enthony.lgrstudio` | `10100` | `1.1.0` | **Nenhuma** (sem `INTERNET`, sem `REQUEST_INSTALL_PACKAGES`) | `C=US, O=Android, CN=Android Debug` (RSA 2048, v2) | `9603d39da8f87fba0f37b5550b3cbaa85a64d7fbb5440736f7ec0e0942a7fd0e` |

### Causas Raiz Confirmadas no Android

1. **Ausência de `android.permission.INTERNET` no manifesto final**: tanto `v1.0.0` quanto `v1.1.0` foram empacotados sem nenhuma `<uses-permission>`. No Android, qualquer abertura de socket TCP/HTTPS pelo motor Rust falha imediatamente por bloqueio do kernel/UID.
2. **Chave debug descartável por execução de CI**: `gh secret list -R enthonyaraujo/controLAB` confirmou **zero secrets configurados** no repositório (`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` e `ANDROID_KEY_PASSWORD` ausentes). Como `build.gradle` fazia fallback silencioso para `signingConfigs.debug`, cada runner efêmero do GitHub Actions gerou uma chave debug diferente (`37b8e408...` na `v1.0.0` e `9603d39d...` na `v1.1.0`).
3. **Ausência de `REQUEST_INSTALL_PACKAGES` e ponte `PackageInstaller`**: não havia permissão nem código JNI/Java para solicitar instalação pelo próprio aplicativo.

## 2. Correções Implementadas

- **Permissões no manifesto (`AndroidManifest.xml`)**:
  - `android.permission.INTERNET`
  - `android.permission.REQUEST_INSTALL_PACKAGES`
  - Registro do receiver não exportado `br.com.enthony.controlab.UpdateInstallReceiver`.
- **Identidade e `versionCode` sem colisões (`build.gradle`)**:
  - `applicationId` preservado: `br.com.enthony.lgrstudio`.
  - Fórmula atualizada para `major * 1_000_000 + minor * 1_000 + patch` (com validação `major <= 2000`, `minor < 1000`, `patch < 1000`).
  - Garante monotonicidade estrita sobre as versões legadas: `v1.0.0` (`10000`) < `v1.1.0` legado (`10100`) < `v1.1.0` novo (`1001000`) < `v1.1.1` (`1001001`) < `v1.2.0` (`1002000`).
- **Assinatura obrigatória de produção**:
  - `build.gradle` falha explicitamente quando `-PrequireReleaseSigning=true` ou `CONTROLAB_REQUIRE_RELEASE_SIGNING=true` está ativo e qualquer variável/arquivo da keystore está ausente.
  - `.github/workflows/build-all.yml` exige os 4 secrets em tags `v*`, valida `aapt2 dump permissions` + `apksigner verify`, rejeita qualquer APK assinado com `CN=Android Debug` e exporta o fingerprint público SHA-256 para `updates.json`.
  - Builds locais de desenvolvimento sem `-PrequireReleaseSigning=true` continuam aceitando chave debug para testes.

## 3. Compatibilidade com APKs Anteriores (`v1.0.0` e `v1.1.0`)

> [!WARNING]
> **Instalações existentes da `v1.0.0` e da `v1.1.0` NÃO podem atualizar diretamente** para a primeira release assinada com chave de produção persistente (nem mesmo entre `v1.0.0` e `v1.1.0` entre si), porque o Android bloqueia atualizações cujo certificado signatário difere da instalação atual (`INSTALL_FAILED_UPDATE_INCOMPATIBLE`).

- O ControLAB **nunca** desinstala o aplicativo automaticamente nem apaga dados do usuário.
- Quando uma incompatibilidade de certificado é detectada (proativamente via `updates.json` ou na inspeção prévia do APK baixado), o aplicativo exibe um aviso explícito e disponibiliza o botão **Exportar backup dos meus dados**.
- A partir da **primeira release pública assinada com a keystore persistente de produção** (ex.: `v1.2.0`), todas as atualizações subsequentes (`v1.2.0 → v1.2.1 → v1.3.0 ...`) ocorrerão **in-place diretamente pelo aplicativo**, preservando preferências, scripts `.m` e diagramas.

## 4. Procedimento Seguro de Backup antes da Migração de Assinatura

Para migrar de `v1.0.0` ou `v1.1.0` (chave debug) para a primeira release de produção:

1. **Se estiver na `v1.0.0` / `v1.1.0` legada**: copie seus scripts `.m` do diretório privado (ou use `adb backup`/cópia manual se o aparelho permitir depuração) antes de desinstalar.
2. **Em versões com o atualizador nativo (caso haja troca futura de chave)**: toque em **Configurações & Sobre → Exportar backup dos meus dados**. O ControLAB copia `files/config/preferences.json` e `files/ControLAB/` para:
   `/sdcard/Android/data/br.com.enthony.lgrstudio/files/backups/controlab-backup-<AAAAMMDD-HHMMSS>/`
3. Copie a pasta de backup para `Downloads` ou para um computador (pois desinstalar o app remove `Android/data/br.com.enthony.lgrstudio/`!).
4. Desinstale a versão legada assinada com chave debug.
5. Instale o novo APK assinado com a chave permanente de produção e restaure seus scripts `.m`.

## 5. Como Gerar e Configurar a Keystore Permanente de Produção (Mantenedor)

> [!CAUTION]
> Nunca versione a keystore (`.jks`/`.p12`), suas senhas ou chaves privadas no repositório Git. Faça backup offline criptografado em pelo menos dois locais seguros — perder a keystore impede atualizar instalações existentes sem desinstalação.

```bash
# 1. Gerar keystore permanente fora do repositório Git
mkdir -p "$HOME/secure-keys/controlab-android"
keytool -genkeypair -v \
  -keystore "$HOME/secure-keys/controlab-android/controlab-release.jks" \
  -storetype PKCS12 \
  -keyalg RSA -keysize 4096 -validity 10000 \
  -alias controlab-release \
  -dname "CN=ControLAB, OU=Engineering, O=Enthony Araujo, C=BR"
chmod 600 "$HOME/secure-keys/controlab-android/controlab-release.jks"

# 2. Codificar em Base64 (linha única) para o GitHub Secret
base64 -w0 "$HOME/secure-keys/controlab-android/controlab-release.jks" > /tmp/keystore.b64
```

Configure os 4 secrets no repositório (`Settings → Secrets and variables → Actions`):

- `ANDROID_KEYSTORE_BASE64`: conteúdo de `/tmp/keystore.b64` (apague o arquivo temporário logo após cadastrar).
- `ANDROID_KEYSTORE_PASSWORD`: senha escolhida no `keytool`.
- `ANDROID_KEY_ALIAS`: `controlab-release`.
- `ANDROID_KEY_PASSWORD`: mesma senha da keystore (em PKCS12, store password e key password coincidem).
