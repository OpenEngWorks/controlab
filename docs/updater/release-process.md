# Processo Seguro de Release e GitHub Actions

A versão `v1.2.0` tem distribuição manual pelo GitHub Releases. Essa tag fica fora do fluxo de publicação automática. Os instaladores desktop vêm da CI do PR validado e o APK exige assinatura de produção local. A release inclui `SHA256SUMS.txt` e não fornece manifesto para instalação automática. A consulta ao iniciar fica desativada por padrão.

## 1. Fluxo Completo em `.github/workflows/build-all.yml`

A CI roda na abertura, reabertura e atualização de PRs para `main`. Pushes em branches, inclusive o merge em `main`, não disparam outra execução. A assinatura Android de produção fica restrita às tags `v*`, que mantêm as validações obrigatórias de release.

O workflow de release foi endurecido para impedir publicações não assinadas, sobrescritas acidentais ou releases incompletas visíveis ao atualizador:

```mermaid
flowchart LR
    TAG["1. Push tag vX.Y.Z"] --> VAL["2. validate-release (SemVer + anti-sobrescrita)"]
    VAL --> LIN["3a. Linux (testes + parity + clippy + fmt + deb/rpm/AppImage)"]
    VAL --> WIN["3b. Windows (build + validate-bundle + NSIS)"]
    VAL --> AND["3c. Android (keystore obrigatória + aapt2 + apksigner)"]
    LIN --> DRAFT["4. prepare-draft-release (SHA256SUMS + updates.json + Ed25519 + verify-release + attestations + draft:true)"]
    WIN --> DRAFT
    AND --> DRAFT
    DRAFT --> APPROVE["5. publish-release (environment: release-approval -> aprovação manual)"]
    APPROVE --> PUB["6. Release Pública no GitHub"]
```

### Etapas Garantidas

1. **Validação da tag (`validate-release`)**: exige formato estrito `vX.Y.Z`, verifica limites do `versionCode` Android (`major <= 2000`, `minor < 1000`, `patch < 1000`) e aborta caso já exista uma release publicada (não rascunho) para a mesma tag.
2. **Compilação multiplataforma e portões científicos**: preserva integralmente `check-sources`, `cargo test --workspace`, `cargo run --release -p xtask -- parity` (152/152 casos), `clippy -D warnings`, `cargo fmt --check`, `desktop-file-validate`, `validate-bundle --ui`, testes de instalação DEB/RPM/AppImage e NSIS silencioso.
3. **Verificação Android obrigatória em tags**: falha imediatamente se qualquer secret `ANDROID_KEYSTORE_*` estiver ausente, compila com `-PrequireReleaseSigning=true`, audita `INTERNET` + `REQUEST_INSTALL_PACKAGES` via `aapt2`, verifica assinatura com `apksigner`, rejeita `CN=Android Debug` e exporta o fingerprint público SHA-256 do certificado.
4. **Geração e assinatura do manifesto (`prepare-draft-release`, environment `release`)**:
   - Executa `cargo xtask release-manifest` gerando `SHA256SUMS.txt`, `updates.json` e `updates.json.sig` (Ed25519 via secret `UPDATER_ED25519_PRIVATE_KEY`).
   - Executa `cargo xtask verify-release --require-signature` como portão independente antes do upload.
   - Emite atestações de proveniência SLSA via `actions/attest-build-provenance@v2`.
   - Cria a GitHub Release em modo **`draft: true`** — releases em rascunho **não** são retornadas pelo endpoint público `releases/latest` e são explicitamente ignoradas pelo cliente `controlab-updater`.
5. **Aprovação editorial manual (`publish-release`, environment `release-approval`)**: somente após a revisão dos artefatos e aprovação explícita do mantenedor no GitHub Environment `release-approval`, o job executa `gh release edit "$GITHUB_REF_NAME" --draft=false`.

## 2. Configurações Pendentes no GitHub (Antes da Próxima Tag Oficial)

Auditoria realizada via `gh secret list -R enthonyaraujo/controLAB` confirmou que atualmente **não há secrets cadastrados**. Antes de publicar a próxima tag oficial (recomendação: `v1.2.0`), o mantenedor deve configurar:

### Repository Secrets (ou Environment `release` / Android)

| Nome | Escopo recomendado | Conteúdo |
|---|---|---|
| `ANDROID_KEYSTORE_BASE64` | Repository / Environment | Keystore PKCS12/JKS permanente de produção em base64 (`base64 -w0`) |
| `ANDROID_KEYSTORE_PASSWORD` | Repository / Environment | Senha da keystore Android |
| `ANDROID_KEY_ALIAS` | Repository / Environment | Alias da chave Android (ex.: `controlab-release`) |
| `ANDROID_KEY_PASSWORD` | Repository / Environment | Senha da chave privada Android |
| `UPDATER_ED25519_PRIVATE_KEY` | Environment `release` | Conteúdo de `updater-ed25519-private.pkcs8.b64` gerado por `cargo xtask updater-keygen` |

### Repository Variables (públicas, não secretas)

| Nome | Conteúdo |
|---|---|
| `CONTROLAB_UPDATER_PUBLIC_KEYS` | Campo `env_spec` (`<key_id>:<public_key_b64>`) gerado por `cargo xtask updater-keygen` |

### GitHub Environments Recomendados

1. **`release`**: restringe acesso a `UPDATER_ED25519_PRIVATE_KEY` apenas para tags `v*` (Deployment branches/tags: `v*`).
2. **`release-approval`**: configure *Required reviewers* com a conta do mantenedor (`enthonyaraujo`) para exigir clique explícito de aprovação antes de promover o rascunho a público.
3. **Releases imutáveis (opcional/recomendado)**: quando habilitado nas configurações do repositório GitHub (*Settings → General → Releases → Enable immutable releases*), protege tags e assets publicados contra alterações pós-publicação.

## 3. Assinatura Authenticode no Windows (Documentação)

Atualmente, os instaladores Windows (`ControLAB-vX.Y.Z-win-x64.exe`) **não** possuem certificado Authenticode configurado. Por transparência e segurança, `updates.json` declara explicitamente `"authenticode_signed": false`.

Caso o projeto adquira um certificado Code Signing (OV/EV ou Azure Trusted Signing) no futuro:

1. Cadastre `WINDOWS_CERT_PFX_BASE64` e `WINDOWS_CERT_PASSWORD` (ou credenciais OIDC do Azure Trusted Signing) em um Environment protegido.
2. No job `windows` do workflow, assine `controlab.exe`, `controlab-engine.exe` e o instalador NSIS final com `signtool.exe sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 ...`.
3. Somente após verificação bem-sucedida (`signtool.exe verify /pa`), atualize `authenticode_signed` e `authenticode_subject` no gerador de manifesto.

## 4. Comandos `xtask` de Release

```bash
# Gerar par de chaves Ed25519 fora do repositório
cargo xtask updater-keygen --output-dir "$HOME/secure-keys/controlab-updater"

# Gerar SHA256SUMS.txt + updates.json + updates.json.sig
cargo xtask release-manifest \
  --dir release \
  --version 1.2.0 \
  --tag v1.2.0 \
  --commit "$(git rev-parse HEAD)" \
  --channel stable \
  --android-abis arm64-v8a \
  --apk-cert-sha256 "<sha256_publico_do_apk>" \
  --sign-key-env UPDATER_ED25519_PRIVATE_KEY

# Verificação independente obrigatória antes do upload
cargo xtask verify-release \
  --dir release \
  --public-key "$CONTROLAB_UPDATER_PUBLIC_KEYS" \
  --require-signature
```
