# GC Background Check

Extensão para Chrome e navegadores baseados em Chromium (Edge, Brave, Opera e similares). Mostra, na lobby da GamersClub, um aviso para jogadores que parecem smurfs ou possíveis cheaters, para você evitar puxar partida contra eles.

> **Aviso de termos.** A extensão lê páginas públicas da GamersClub e consulta a Steam Web API. Os termos de uso da GamersClub e da Steam **ainda não foram avaliados** para esse tipo de coleta automatizada. Não publique a extensão antes dessa revisão.

## O que a extensão faz

- Na lobby (`gamersclub.com.br/lobby`), lê os jogadores visíveis.
- Para cada jogador, consulta o perfil GC e a Steam Web API, e avalia padrões de suspeita: banimento VAC ou de comunidade, conta Steam nova com poucas horas de CS2, estatísticas acima da média quando visíveis.
- Mostra um selo ao lado do nome: **aviso** (amarelo) ou **alerta** (vermelho). O tooltip mostra o motivo. O alerta também aparece como faixa no topo, com a recomendação de evitar a partida.
- Não bloqueia salas, não reporta jogadores e não altera nada no site.

Os limiares dos padrões são provisórios e ainda dependem de definição do produto.

## Instalação

### 1. Pré-requisitos (para gerar o pacote)

- Rust com o target WASM: `rustup target add wasm32-unknown-unknown`
- CLI do wasm-bindgen na mesma versão do crate: `cargo install wasm-bindgen-cli --version 0.2.130 --locked`

### 2. Gerar o pacote

Na raiz do repositório:

```bash
bash scripts/build.sh
```

O script roda os testes, compila para nativo e para WASM, e gera o glue JS em `extension/pkg/`. Ele termina com `[gc-check] OK` quando tudo passa.

### 3. Carregar a extensão sem empacotar

1. Abra a página de extensões do navegador:
   - Chrome: `chrome://extensions`
   - Edge: `edge://extensions`
   - Brave: `brave://extensions`
   - Opera: `opera://extensions`
2. Ative o **Modo do desenvolvedor**.
3. Clique em **Carregar sem compactação** (ou equivalente).
4. Selecione a pasta `extension/` deste repositório.

## Configuração da chave Steam

A extensão precisa de uma chave da Steam Web API, que é pessoal. Cada pessoa usa a própria.

1. Gere a sua chave em `steamcommunity.com/dev/apikey`.
2. Abra as opções da extensão e cole a chave no campo.
3. A tela confirma se a chave foi aceita antes de salvar.

A chave fica em `chrome.storage.local`, no seu navegador. Ela não é cifrada pela extensão. Não a compartilhe, e não a cole em capturas de tela.

## Limitações

- **Dados ocultos:** a GamersClub mostra KDR, ADR, HS% e rating só para assinantes. Quando esses dados estão ocultos, os padrões correspondentes não são avaliados.
- **Perfil Steam privado:** a Steam não informa as horas de CS2 de perfis privados. Esses jogadores aparecem como "dados insuficientes", e não como suspeitos.
- **Não é prova:** o selo indica um padrão estatístico, não uma comprovação de trapaça. Use como um aviso, não como acusação.
- **Só na lobby:** a extensão não atua dentro da partida.
- **Dependência do DOM:** se a GamersClub mudar o layout da lobby, a leitura dos jogadores pode parar de funcionar até ser ajustada.

## Desenvolvimento

- Testes e validação: `bash scripts/build.sh`
- Comandos de validação e estado atual: `docs/agents/validation.md`
- Cards e progresso: `tasks/INDEX.md`
- Documento de produto: `docs/product/gc-background-check.md`
