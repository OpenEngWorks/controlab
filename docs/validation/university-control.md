# Validação de controle, scripts e telas em 22/12/2026

Os ensaios cobrem modelos contínuos, scripts aceitos pelo Studio e configurações de tela específicas. Os resultados dependem da grade temporal, da precisão numérica e das hipóteses de cada método. Há uma divergência documentada com o MATLAB na margem de ganho de uma planta com polos sobre o eixo imaginário.

Na execução final no Linux, 440 testes passaram e nenhum falhou. As três suítes opcionais de MATLAB passaram em execução separada. Também passaram a formatação, o Clippy com avisos tratados como erros, o build de produção, a auditoria de fontes e os 152 casos de paridade histórica.

## Exercícios de controle

### Estabilidade e margens do MIT

O [MIT OpenCourseWare, 16.30/31, lista 2, questões 1 e 2](https://ocw.mit.edu/courses/16-30-feedback-control-systems-fall-2010/53936a0829dff6d3a3a0adaa3d83705b_MIT16_30F10_assn02.pdf#page=1) fornece as plantas. Os resultados abaixo foram calculados para realimentação unitária negativa. Da questão 2 foi usada a planta nominal. Os testes estão em [university_control.rs](../../crates/control-engine/tests/university_control.rs).

| Item | Polos no semiplano direito, aberta → fechada | Margem de ganho linear | Margem de fase | MATLAB R2022b, ganho e fase |
|---|---|---|---|---|
| 1a | 0 → 2 | 0,03240741 | −33,01077° | 0,03240743 e −33,01077° |
| 1b | 1 → 0 | 0,60352941 | 19,85068° | 0,60352946 e 19,84967° |
| 1c | 0 → 0 | ∞ | 65,25750° | 0,00098917 e 65,25750° |
| 2, nominal | 0 → 0 | 1,33264816 | 9,30693° | 1,33264863 e 9,30701° |

Os polos do eixo imaginário ficam fora da contagem estrita da primeira coluna numérica. Nos três itens da questão 1, conferimos a contagem fechada com Routh aplicado a $D+N$ e os campos de Nyquist com a convenção $N_{voltas}=Z-P$.

- Em 1a, $D+KN=s^3+1{,}4s^2+(0{,}4+4{,}8K)s+24K$. A condição de fronteira é $1{,}4(0{,}4+4{,}8K)=24K$. O LGR deve cruzar em $K=7/216$ e $s=\pm j\sqrt{5}/3$. A saída tem quatro casas decimais, com tolerância de 0,000051 para cada coordenada.
- Em 1b, a condição de Routh é $6{,}1(-15{,}4+30K)=-1{,}6+30K$ no limite. A margem abaixo de 1 indica perda de estabilidade ao **reduzir** o ganho. Para conferir a fase, a equação de módulo unitário é $(x+0{,}01)(x+4)(x+64)=900(x+1)$, com $x=\omega^2$. A raiz positiva dá $\omega\approx3{,}08461942$ rad/s. A avaliação direta da fase difere em cerca de 0,001° da saída de `margin`.
- **Em 1c, 2 rad/s é um polo.** Para $G=0{,}1(s+0{,}1)/((s+5)(s^2+4))$, a parte imaginária de $G(j\omega)$ é $0{,}49\omega/[(25+\omega^2)(4-\omega^2)]$. Ela não se anula em frequência positiva finita onde a função existe. Em zero o ganho é positivo. O MATLAB indicou 2,0000092 rad/s, junto à singularidade. A verificação analítica prevalece para essa margem. Routh também dá $5(4+0{,}1K)>20+0{,}01K$ para todo $K>0$. O teste exige margem infinita e ausência de cruzamento de fase finito.
- Em 2, mesmo limitando a figura a 0,1–1 rad/s, o motor obteve cruzamento de fase em 9,317875 rad/s e de ganho em 8,171376 rad/s. A comparação com o MATLAB usa tolerâncias absolutas de $10^{-5}$ rad/s, $10^{-6}$ em ganho e $10^{-4}$ grau em fase.

Para repetir a conferência em MATLAB com Control System Toolbox, use o trecho abaixo. O laço pertence ao programa de referência externo.

```matlab
format long g
s = tf('s');
plants = {60*(s/5+1)/(s*(s/0.4+1)*(s+1)), ...
          30*(s+1)/((s+0.1)*(s-2)*(s+8)), ...
          0.1*(s+0.1)/((s+5)*(s^2+4)), ...
          (10*s+1)/((s+1)*(s/3.16+1)^2*(s/10+1))};
for i = 1:numel(plants)
    G = plants{i};
    [gm,pm,wcg,wcp] = margin(G);
    disp([gm,pm,wcg,wcp])
    disp(pole(feedback(G,1)))
end
stepinfo(2/(s^2+12*s+20.02))
place([-10 1; -0.02 -2], [0; 2], [-5+1i -5-1i])
```

### Motor CC da Universidade de Michigan

O CTMS apresenta a [resposta do motor](https://ctms.engin.umich.edu/CTMS/index.php?example=MotorSpeed&section=SystemAnalysis) e o [projeto por realimentação de estados](https://ctms.engin.umich.edu/CTMS/?example=MotorSpeed&section=ControlStateSpace). Usamos $C=[1,0]$, $D=0$ e as matrizes do comando `place`. Controlabilidade e observabilidade têm posto 2. Os polos desejados $-5\pm j$ resultam em $K=[12{,}99,-1]$, com tolerância absoluta de $10^{-10}$.

| Grandeza para degrau unitário | ControLAB | Referência |
|---|---|---|
| Função de transferência | $2/(s^2+12s+20{,}02)$ | $C(sI-A)^{-1}B+D$ |
| Ganho DC | 0,0999000999 | $2/20{,}02$ |
| Sobressinal | 0% | 0% |
| Subida de 10% a 90% | 1,135284 s | 1,135057 s no MATLAB |
| Acomodação a 2% | 2,065516 s | 2,065201 s no MATLAB e 2,07 s no CTMS |

A grade do módulo contém 4.000 amostras em 10 s. O limite de 0,0026 s para os tempos cobre um intervalo de amostragem. No Studio, [o teste analítico](../../crates/mscript/tests/academic_validation.rs) compara as 501 ordenadas do script a seguir com os modos exponenciais de taxas $6\pm\sqrt{15{,}98}$, com tolerância de $10^{-12}$.

```matlab
s = tf('s');
G = 2/(s^2+12*s+20.02);
k = dcgain(G)
[y,t] = step(G,0:0.01:5);
plot(t,y);
```

### Casos de limite

- O degrau estável usa o ganho DC como valor final. Um degrau negativo usa o sentido da variação para calcular subida e sobressinal. A largura de banda usa o módulo do ganho DC.
- Um sistema sem limite estável não recebe um valor final por extrapolação. Sem alvo não nulo, as métricas relativas ficam indisponíveis. Uma janela que termina antes de atingir o alvo ou entrar na faixa de acomodação também deixa pico e sobressinal em aberto. O pico informado é amostral e pode ocorrer na última amostra de uma resposta monótona. A acomodação considera apenas o restante da janela observada. Amplie a janela e refine a grade em sistemas lentos ou oscilatórios.
- Os erros estacionários consideram a estabilidade da malha com realimentação unitária. Em Routh, a avaliação numérica preserva as raízes em $K=0$ e distingue polos simples e repetidos no eixo. Polos muito próximos e ordens altas continuam sensíveis ao condicionamento.
- A [validação acadêmica anterior](academic-validation.md) cobre os 19 casos de LGR e as 9 questões de controladores. Um teste aprovado pode confirmar uma restrição inviável ou uma especificação descumprida pelo controlador.

## Interpretador .m

As três suítes opcionais rodaram com MATLAB R2022b. Para valores finitos, usamos $|v-r|/\max(1,|r|)$, onde $r$ é a referência.

| Suíte | Evidência | Critério |
|---|---|---|
| [Numérica](../../crates/mscript/tests/matlab_reference.rs) | 120 casos, mais três saídas de `class` e `disp` | Dimensões, tipo lógico, armazenamento complexo, partes real e imaginária, NaN e infinitos. Tolerância de $10^{-12}$ |
| [Controle](../../crates/mscript/tests/control_matlab_reference.rs) | 28 casos e 10.828 valores. Maior erro escalado de $1{,}565\times10^{-13}$ | Limite de $2\times10^{-9}$ |
| [Gráficos](../../crates/mscript/tests/graphics_matlab_reference.rs) | 7 curvas e 3.231 pontos. Maior erro escalado de $7{,}116\times10^{-15}$ | Limite de $2\times10^{-9}$. Conferência de saída numérica, figura e três entradas inválidas |

Os testes exercitam as 37 funções registradas em [runtime.rs](../../crates/mscript/src/runtime.rs), com combinações selecionadas de argumentos.

| Grupo | Funções exercitadas |
|---|---|
| Construção e dimensão | `zeros`, `ones`, `eye`, `true`, `false`, `linspace`, `reshape`, `size`, `ndims`, `length`, `numel` |
| Operações numéricas | `sum`, `mean`, `det`, `sin`, `cos`, `tan`, `sqrt`, `abs`, `exp`, `log` |
| Complexos e tipos | `complex`, `real`, `imag`, `conj`, `logical`, `double`, `isreal`, `islogical`, `class` |
| Controle e apresentação | `tf`, `pid`, `feedback`, `step`, `dcgain`, `plot`, `disp` |

Também há testes de operadores, indexação, múltiplas saídas, comentários, continuação de linha, sessão, `clear`, cancelamento, limites e dos quatro exemplos embutidos. A comparação gráfica reutiliza no MATLAB os instantes escolhidos pelo Studio. A escolha automática da grade pode diferir.

O interpretador implementa um subconjunto da linguagem. Ficam fora desta cobertura o MATLAB completo, blocos como `if`, `for`, `while` e `function`, sistemas discretos, resolução geral de sistemas retangulares ou matriciais complexos e opções avançadas de figuras. O módulo de controle do Studio limita a ordem a 16 e as grades a 100.000 amostras. Há limites adicionais de trabalho e memória.

## Telas e plataformas

Os [testes da interface](../../native/src/ui_tests.rs) renderizam os seis formulários de análise em cada configuração abaixo. Em 78 combinações conferem a geometria, a escala aplicada e a presença do texto de **Calcular** dentro da área visível. A mesma sessão muda de tamanho entre resoluções. Testes específicos cobrem figuras, fórmulas e ausência de valores inventados para métricas indefinidas.

| Perfil simulado | Resolução física e escala |
|---|---|
| Celular | 640×1136 a 2×, 720×1280 a 2×, 1080×2400 a 3×, 1280×720 a 2× |
| Tablet | 1536×2048 e 2048×1536 a 2× |
| Desktop | 1280×720 e 1366×768 a 1×, 1920×1080 a 1,25× e 2×, 2560×1440 a 1,5×, 3440×1440 a 1×, 3840×2160 a 2× |

Em Linux, também geramos 12 capturas de janelas nativas com compositor virtual, de 320×568 a 3840×2160. A [tela de controladores](assets/controllers-360x640.png) ilustra o uso de uma coluna em 360×640. Equações ainda maiores admitem rolagem horizontal.

No emulador Android 14 x86_64, executamos `degrau_segunda_ordem.m` em telefone de 720×1280 a 320 dpi e em tablet de 768×1024 a 160 dpi. Conferimos a galeria também em 1024×768. O [gráfico do Studio](assets/android-studio-step.png) preserva espaço entre o título vertical e os números. No [módulo temporal do tablet](assets/android-tablet-time.png), $G=4/(s^2+2s+4)$ retornou 16,3% de sobressinal, pico em 1,81 s e valor final 1, de acordo com $100e^{-\pi/\sqrt{3}}$, $\pi/\sqrt{3}$ e $G(0)$.

Na VM Windows 11, 16 programas de teste x86_64 executaram as suítes de `mscript`, `time_frequency` e `university_control`. Houve 97 aprovações e três testes opcionais de MATLAB reservados ao Linux. Essa contagem se sobrepõe à suíte do Linux. A interface Windows ficou pendente por indisponibilidade da dependência `accesskit_windows` no cache offline. Não houve validação em monitores ou aparelhos físicos, Android ARM, iOS ou macOS.

## Reprodução

Na raiz do repositório, com a cadeia Rust e os pacotes do arquivo de lock já disponíveis, execute os comandos abaixo. Os testes de integração do atualizador precisam de comunicação local e alguns testes de propriedades usam subprocessos.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --locked --offline --all-targets -- -D warnings
cargo test --workspace --locked --offline --no-fail-fast
cargo build --workspace --locked --offline --release
target/release/xtask check-sources
target/release/xtask parity
# Opcional em Linux com MATLAB e Control System Toolbox
cargo test --release --locked --offline -p mscript -- --ignored --nocapture
```

A paridade congelada com o Python legado conferiu 152 casos e 260 recursos visuais. O adaptador de testes usa `step_reference="last_sample"` nas respostas temporais para reproduzir a convenção histórica, preservando as referências e tolerâncias. O comportamento padrão `dc_gain` é verificado pelos [testes temporais](../../crates/control-engine/tests/time_frequency.rs) e pelos exemplos universitários. O teste de paridade verifica conteúdo e formato de imagens. As verificações de disposição na tela são separadas.

Para repetir o build Android de teste, configure o SDK e o NDK locais e rode o Gradle na pasta `native/android`.

```bash
CARGO_NET_OFFLINE=true bash ./gradlew --offline --no-daemon -PnativeOffline=true -PnativeAbis=x86_64 assembleDebug
```
