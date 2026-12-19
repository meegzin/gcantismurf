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
| Formatação | `cargo fmt --check` | **Sim** |
| Lint | `cargo clippy --all-targets -- -D warnings` | **Sim** |
| Testes | `cargo test` | **Sim** (120 testes unitários) |
| Build WASM | `cargo build --target wasm32-unknown-unknown` | **Sim** |

### 2. Pacote da extensão Chrome (`extension/`)

O pacote não tem código próprio de teste ou lint; sua checagem é o script de build, que compila o crate e gera o JS glue em `extension/pkg/`.

| Etapa | Comando | Passa hoje? |
|---|---|---|
| Build completo + glue | `bash scripts/build.sh` | **Sim** (executa `cargo test`, build nativo, build WASM e `wasm-bindgen --target web --out-dir extension/pkg`) |

Fmt, clippy e test do pacote da extensão são os mesmos do crate (workspace 1); não há comandos separados.

Nenhum comando de deploy ou publicação faz parte da validação.

## Estado atual (2026-12-18, integração após TASK-010)

- `cargo fmt --check`: exit 0.
- `cargo clippy --all-targets -- -D warnings`: exit 0.
- `cargo test`: exit 0, 120 passed.
- `cargo build --target wasm32-unknown-unknown`: exit 0.
- `bash scripts/build.sh`: exit 0, `[gc-check] OK`.

Correções aplicadas para zerar as falhas anteriores: `cargo fmt` em todo o crate; `bool::then` virou `then_some` em `src/rules/mod.rs`; `&String` virou `&str` em `src/cache.rs`; `wasm-bindgen` movido para `[target.'cfg(target_arch = "wasm32")'.dependencies]`, já que só o build WASM o usa.

## Known failures

Nenhuma no momento.

## Fora desta validação

- CI automatizado (`.github/workflows/`): não configurado. Arquivos de workflow são protegidos e exigem confirmação explícita do usuário.
- Teste de falha proposital do `cargo test` (critério de borda do TASK-011): não repetido aqui; é verificação única.
