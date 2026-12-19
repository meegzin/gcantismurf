# Extensão de background-check para GamersClub (alerta de smurf e cheater)

> *Este documento foi gerado por IA a partir de sparring com o product owner.*

## Problem

Na lobby da GamersClub (CS2), o jogador não tem como saber, antes de entrar numa sala, se algum adversário é smurf (conta com nível de habilidade muito acima do que o perfil sugere) ou possível cheater. Isso gera partidas desequilibradas e a sensação de jogar contra alguém que não deveria estar ali.

Hoje a checagem é manual: abrir o perfil de cada jogador, olhar a Steam e tentar deduzir. Nenhuma evidência quantitativa foi fornecida; o problema foi descrito pelo product owner.

## Who it's for

Jogadores de CS2 da GamersClub que procuram salas na lobby e querem evitar partidas contra smurfs ou cheaters. Usuário de Chrome ou de navegadores baseados em Chromium (Edge, Brave, Opera e similares).

## Success criteria

Critérios escolhidos no sparring: **velocidade** e **cobertura**. Não há casos conhecidos ainda, então precisão fica como risco aberto (ver Open questions).

- **Velocidade:** o alerta aparece na lobby em poucos segundos após ela carregar. Meta numérica a confirmar (proposta: até 2 s para a maioria das salas).
- **Cobertura:** percentual de jogadores visíveis na lobby que recebe um background-check concluído, sem erro ou timeout. Meta numérica a confirmar (proposta: ≥ 90%).
- Jogadores com perfil Steam privado não contam como falha de cobertura: aparecem como "dados insuficientes" (ver Open questions).

## Scope
### In

- Extensão para Chrome e navegadores baseados em Chromium.
- Checagem automática dos jogadores visíveis ao carregar a lobby, com cache do resultado.
- Dois níveis de sinal na tela:
  - **Aviso:** sinal fraco, visível mas sem destaque forte.
  - **Alerta:** suspeita forte, com a mensagem de que o jogador é suspeito e de que se deve evitar puxar partida contra ele.
- Padrões de suspeita (valores numéricos a definir, ver Open questions):
  - Banimento VAC ou de comunidade na Steam (sinal objetivo, via Steam Web API).
  - Conta Steam nova combinada com poucas horas de CS2.
  - Estatísticas muito acima da média, quando visíveis no perfil GC.
- Chave da Steam Web API informada pelo próprio usuário, guardada localmente.
- Alerta grave (nível alerta, motivo "banido na FACEIT") quando o jogador tem ban registrado na FACEIT. A consulta usa a chave FACEIT do próprio usuário.
- Dados vindos de duas fontes: o perfil GC (público ou visível ao usuário logado) e a Steam Web API.

### Out

- Bloquear ou recusar sala automaticamente.
- Reportar jogador à GamersClub ou a qualquer outro serviço.
- Checagem dentro da partida (só na lobby).
- Chave da Steam embutida na extensão.
- Backend próprio para guardar a chave ou fazer proxy de requisições.
- Navegadores fora da família Chromium (Firefox e outros não foram citados).
- Padrão de desvio padrão de desempenho em partidas recentes. Fora do MVP por decisão do product owner: não há fonte legal e gratuita com várias partidas por jogador.
- Usar endpoints da GamersClub que devolvem estatísticas ocultas para não-assinantes (ex.: `/api/box/history`). Isso contorna o paywall do serviço, e a extensão não faz isso.
- Acesso a estatísticas que a GamersClub só mostra a assinantes (KDR, ADR, HS%, rating). Quando ocultas, o padrão correspondente simplesmente não é avaliado.

## Acceptance criteria

- Dado que o usuário tem a extensão instalada e uma chave da Steam configurada, quando abre a lobby da GamersClub, então os jogadores visíveis são checados e o resultado aparece sem ação manual.
- Dado um jogador com banimento VAC ou de comunidade na Steam, quando a lobby é checada, então ele recebe o nível de alerta.
- Dado um jogador com perfil Steam privado, quando a lobby é checada, então ele aparece como "dados insuficientes" e não como suspeito.
- Dado um jogador cujo resultado já está em cache dentro da validade, quando a lobby é recarregada, então a Steam e o perfil GC não são consultados de novo.
- Dado que nenhuma chave da Steam está configurada, quando a lobby carrega, então a extensão pede a chave em vez de falhar em silêncio.
- A extensão nunca bloqueia, altera ou envia nada para a GamersClub: apenas mostra o aviso na tela.

## Constraints & dependencies

- **Dados da GamersClub:** o perfil `/jogador/<id>` mostra Steam ID 64, idade da conta Steam, data de registro na GC e contagem de partidas. KDR, ADR, HS%, rating e o histórico detalhado ficam ocultos ("???") para quem não é assinante. Os padrões precisam funcionar com esse conjunto reduzido.
- **Steam Web API:** exige chave e só entrega horas de CS2 se o perfil Steam estiver público. Perfis privados são tratados como "dados insuficientes".
- **Chave da Steam:** fica com o usuário. Não é compartilhada nem embutida.
- **Login na GamersClub:** a lobby exige sessão logada. A extensão depende do que o usuário já vê ao navegar.
- **Limites de uso:** a checagem de ~15 salas com vários jogadores cada gera muitas requisições. Precisa de cache e de limite de taxa (rate limit) da Steam. Detalhes técnicos ficam para `/create-tasks`.
- **Termos de uso:** a GamersClub e a Steam têm termos próprios para coleta automatizada. Ainda não foram avaliados (ver Open questions).

## Open questions

| Question | Owner | Status |
|---|---|---|
| Valores numéricos de cada padrão: o que conta como "conta Steam nova" (meses), "poucas horas de CS2" (horas), "stats muito acima da média" (limiar) e "desvio padrão muito alto" (valor). | product owner | aberto — definir antes da implementação |
| Quais padrões geram **aviso** e quais geram **alerta**. | product owner | aberto |
| Meta numérica de velocidade (proposta: até 2 s) e de cobertura (proposta: ≥ 90%). | product owner | aberto |
| Validação de precisão: nenhum caso conhecido de smurf ou cheater foi fornecido. É preciso um conjunto de perfis rotulados para medir falsos positivos. | product owner | aberto — risco alto de acusar inocente |
| Desvio padrão em partidas recentes: decidido fora do MVP. Reabrir só com uma fonte legal de histórico por jogador (ex.: API pública do Leetify, a verificar). | product owner | decidido — fora do MVP |
| Perfil Steam privado: confirmar que é "dados insuficientes" e não sinal de suspeita. | product owner | aberto (proposta: insuficiente, não suspeito) |
| Termos de uso da GamersClub e da Steam permitem a coleta automatizada da lobby? | product owner | aberto — bloqueante antes de publicar |
| Validade do cache e limite de requisições por minuto para a Steam Web API. | tech lead | aberto |
| Texto exato do alerta de "suspeito" e do aviso. | product owner | aberto |
