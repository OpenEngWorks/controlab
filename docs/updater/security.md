# Segurança, Integridade e Autenticidade das Atualizações

## 1. Modelo de Defesa em Profundidade

O ControLAB trata integridade e autenticidade como camadas independentes e complementares:

| Camada | Mecanismo | Protege contra |
|---|---|---|
| **Transporte** | HTTPS obrigatório via `ureq` + `rustls` + `webpki-roots` | Interceptação em trânsito e downgrade HTTP |
| **Origem / Redirecionamentos** | `UrlPolicy::production()` valida esquema `https` e host em cada salto (máx. 5–6 saltos): `api.github.com`, `github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`, `github-releases.githubusercontent.com`, `codeload.github.com` | Redirecionamentos abertos, SSRF, hosts não oficiais e URLs com credenciais embutidas |
| **Integridade** | `SHA256SUMS.txt` + campo `sha256` em `updates.json` + conferência de tamanho exato (`Content-Length` e bytes gravados) + revalidação SHA-256 imediatamente antes da instalação (defesa TOCTOU) | Downloads corrompidos, truncados ou modificados em disco |
| **Autenticidade** | Assinatura destacada **Ed25519** (`updates.json.sig`) sobre os bytes exatos de `updates.json`, verificada com chave pública embarcada em tempo de compilação (`CONTROLAB_UPDATER_PUBLIC_KEYS`) | Adulteração de manifesto/checksums, comprometimento parcial de espelhos ou ataques de substituição |
| **Anti-Downgrade** | Comparação SemVer 2.0.0 (`candidate > current`) + verificação de `versionCode > installedVersionCode` no Android | Ataques de rollback para versões vulneráveis |
| **Sanitização e Privilégios** | `validate_filename` bloqueia `/`, `\`, `..` e caracteres de controle; comandos de instalação usam `argv` direto sem shell (`Command::new`); GUI nunca roda como `root` | Path traversal, injeção de comando e escalada indevida |

> [!IMPORTANT]
> Um checksum SHA-256 isolado **não** é tratado como prova de autenticidade. Se um atacante adulterar simultaneamente um instalador e `SHA256SUMS.txt`, a assinatura Ed25519 sobre `updates.json` falhará porque a chave privada permanece isolada no ambiente protegido de release.

## 2. Esquema do Manifesto (`updates.json`) e Assinatura (`updates.json.sig`)

### `updates.json` (`schema_version = 1`)

Cada release oficial publica `updates.json` contendo:

- `schema_version`: `1`
- `app`: `"ControLAB"`
- `version` e `tag`: versão SemVer e tag Git de origem (devem coincidir)
- `commit`: SHA completo do commit Git
- `channel`: `"stable"` (ou `"beta"` / `"test"`)
- `published_at`: timestamp RFC 3339 UTC
- `release_notes`: notas de lançamento
- `key_id`: identificador determinístico de 16 caracteres hex (`SHA-256(pubkey)[0..8]`)
- `artifacts[]`: `platform`, `arch`, `format`, `filename`, `url`, `size`, `sha256`, `min_system` (`glibc`, `windows_min`, `android_min_sdk`, `android_application_id`, `android_version_code`, `android_abis`) e `signature` (`android_cert_sha256`, `authenticode_signed`, `authenticode_subject`)

### `updates.json.sig`

Envelope JSON contendo:

- `schema_version`: `1`
- `algorithm`: `"Ed25519"`
- `key_id`: identificador da chave pública esperada
- `manifest_sha256`: SHA-256 hex dos bytes exatos de `updates.json`
- `signature_b64`: assinatura Ed25519 (64 bytes em base64 padrão) sobre os bytes exatos de `updates.json`

## 3. Política Explícita para Releases Legadas e Falhas

Implementada em `AuthenticityPolicy::authorize_install`:

1. **`SignatureStatus::Verified` + `IntegrityStatus::Verified`**: instalação nativa pelo aplicativo **autorizada** (sempre mediante confirmação explícita do usuário).
2. **`SignatureStatus::UnsignedLegacy`** (como `v1.0.0` e `v1.1.0`, publicadas antes deste sistema): o aplicativo exibe a disponibilidade da release, informa explicitamente *"Sem assinatura Ed25519 (release legada)"* e **bloqueia a instalação automática**. O usuário mantém a opção de abrir a página oficial no GitHub Releases para inspeção manual.
3. **`SignatureStatus::UntrustedKey`** ou **`SignatureStatus::Invalid`**: rejeição imediata; arquivos temporários `.part` são removidos e a instalação é bloqueada.
4. **Falha de integridade SHA-256 ou divergência de tamanho**: arquivo temporário descartado imediatamente por `TempFileGuard` (RAII) antes de alcançar o diretório `verified/`.

## 4. Geração, Armazenamento, Rotação e Recuperação de Chaves Ed25519

### Geração inicial (fora do repositório Git)

```bash
cargo xtask updater-keygen --output-dir "$HOME/secure-keys/controlab-updater"
```

O comando recusa gravar dentro do repositório Git, gera a chave privada PKCS#8 (`updater-ed25519-private.pkcs8.b64`, permissão `0600`) e o resumo público (`updater-ed25519-public.json`).

### Configuração no GitHub

1. **Secret protegido** (Environment `release`): `UPDATER_ED25519_PRIVATE_KEY` = conteúdo de `updater-ed25519-private.pkcs8.b64`.
2. **Repository Variable pública**: `CONTROLAB_UPDATER_PUBLIC_KEYS` = campo `env_spec` (`<key_id>:<public_key_b64>`).
3. Guarde uma cópia criptografada offline (cofre de senhas / mídia criptografada) do arquivo privado. **Nunca** versione chaves privadas no Git.

### Rotação de chaves sem quebrar instalações existentes

`CONTROLAB_UPDATER_PUBLIC_KEYS` aceita múltiplas chaves separadas por vírgula (`key_old:base64_old,key_new:base64_new`):

1. **Fase 1 (transição)**: gere o novo par Ed25519, adicione `key_new` ao lado de `key_old` em `CONTROLAB_UPDATER_PUBLIC_KEYS` e lance uma versão intermediária assinada ainda com `key_old` (ou distribua builds que confiam em ambas).
2. **Fase 2 (troca de assinatura)**: atualize o secret `UPDATER_ED25519_PRIVATE_KEY` para `key_new`. Usuários na versão intermediária validarão `key_new` sem atrito.
3. **Fase 3 (revogação)**: remova `key_old` de `CONTROLAB_UPDATER_PUBLIC_KEYS` após o período de migração ou imediatamente em caso de comprometimento.

### Recuperação em caso de comprometimento ou perda da chave privada

- **Perda sem comprometimento**: gere novo par, publique release manual informando a transição e atualize `CONTROLAB_UPDATER_PUBLIC_KEYS` + `UPDATER_ED25519_PRIVATE_KEY`. Versões anteriores rejeitarão a nova chave (`UntrustedKey`) e orientarão o usuário a baixar o instalador diretamente pelo GitHub Releases.
- **Comprometimento suspeito**: revogue imediatamente o secret no GitHub, remova o `key_id` comprometido de `CONTROLAB_UPDATER_PUBLIC_KEYS`, rotacione a chave e publique uma nota de segurança no repositório.

## 5. Canal Isolado de Testes E2E

Overrides de teste (`CONTROLAB_UPDATE_TEST_FEED_URL`, `CONTROLAB_UPDATE_TEST_PUBKEY`, `CONTROLAB_UPDATE_TEST_CHANNEL`) são resolvidos **exclusivamente em tempo de compilação** (`option_env!`). Binários de produção nunca leem variáveis de ambiente ou arquivos locais para substituir o endpoint do GitHub ou as chaves públicas confiáveis.
