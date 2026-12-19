# Validação (cargo fmt, clippy, test, wasm)

Contrato de validação do projeto. Todo card precisa passar pelos comandos desta página antes de ser aceito.

budget: 500 changed production lines (default)

## Pré-requisitos

- Toolchain Rust estável com `rustfmt` e `clippy`: `rustup component add rustfmt clippy`
- Target WASM: `rustup target add wasm32-unknown-unknown`
- CLI `wasm-bindgen` na mesma versão da crate (`0.2.130`): `cargo install wasm-bindgen-cli --version 0.2.130`

Medição feita em uma máquina onde `rustfmt`/`clippy` foram instalados por `rustup component add` e o target e o CLI `wasm-bindgen 0.2.130` já existiam. Os comandos de instalação acima não foram reexecutados literalmente.

## Workspaces e comandos

### 1. Crate Rust (raiz do repositório, `Cargo.toml`)

| Etapa | Comando | Passa hoje? |
|---|---|---|
| Formatação | `cargo fmt --check` | **Não** (ver Known failures) |
| Lint | `cargo clippy --all-targets -- -D warnings` | **Não** (ver Known failures) |
| Testes | `cargo test` | **Sim** (49 testes unitários) |
| Build WASM | `cargo build --target wasm32-unknown-unknown` | **Sim** |

### 2. Pacote da extensão Chrome (`extension/`)

O pacote não tem código próprio de teste ou lint; sua checagem é o script de build, que compila o crate e gera o JS glue em `extension/pkg/`.

| Etapa | Comando | Passa hoje? |
|---|---|---|
| Build completo + glue | `bash scripts/build.sh` | **Sim** (executa `cargo test`, build nativo, build WASM e `wasm-bindgen --target web --out-dir extension/pkg`) |

Fmt, clippy e test do pacote da extensão são os mesmos do crate (workspace 1); não há comandos separados.

Nenhum comando de deploy ou publicação faz parte da validação.

## Medição (2026-12-18, branch `TASK-011`, a partir de `06e13e6`)

- `cargo fmt --check`: exit 1. 38 blocos de diferença em 6 arquivos (`src/cache.rs`, `src/profile/parse.rs`, `src/rules/mod.rs`, `src/steam/client.rs`, `src/steam/json.rs`, `src/steam/model.rs`).
- `cargo clippy --all-targets -- -D warnings`: exit 101. Lib: 2 erros (`src/rules/mod.rs`). Lib de testes: 3 erros (os 2 da lib + `src/cache.rs:172`). Warning de manifesto em `Cargo.toml`. Lista abaixo.
- `cargo test`: exit 0. `49 passed; 0 failed`.
- `cargo build --target wasm32-unknown-unknown`: exit 0.
- `bash scripts/build.sh`: exit 0, `[gc-check] OK`; gera `extension/pkg/` (ignorado pelo git).

Nenhum arquivo de `src/`, `Cargo.toml` ou `extension/` foi alterado para esta medição.

## Known failures (not yet fixed)

Registradas aqui e não corrigidas por este card (regra: não desligar a regra, corrigir em card próprio).

1. **fmt** — `cargo fmt --check` falha em `src/cache.rs`, `src/profile/parse.rs`, `src/rules/mod.rs`, `src/steam/client.rs`, `src/steam/json.rs`, `src/steam/model.rs`. Correção: `cargo fmt` em um commit dedicado, sem outras mudanças.
2. **clippy `unnecessary_lazy_evaluations`** (clippy: "unnecessary closure used with `bool::then`") — `src/rules/mod.rs:131` e `src/rules/mod.rs:142`.
3. **clippy `ptr_arg`** (clippy: "writing `&String` instead of `&str`") — `src/cache.rs:172`.
4. **clippy manifest** — `Cargo.toml:11`: dependência `wasm-bindgen` reportada como não usada pelo código Rust (`unused dependency`). Warning do lint de manifesto, emitido na mesma execução; não foi testado isoladamente se `-D warnings` o torna falha. Correção: remover a dependência se não for necessária, ou confirmar o uso.

Os itens 2 e 3 são erros de clippy; o item 4 é warning do lint de manifesto. Após corrigir os itens 2 e 3, rodar clippy de novo: pode haver erros que hoje não aparecem.

## Fora desta validação

- CI automatizado (`.github/workflows/`): não configurado. Arquivos de workflow são protegidos e exigem confirmação explícita do usuário.
- Teste de falha proposital do `cargo test` (critério de borda do TASK-011): não repetido aqui; é verificação única.
