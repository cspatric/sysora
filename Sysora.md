# Sysora — Autonomous Infrastructure Intelligence

**Documento de visão, arquitetura e especificação inicial para Claude Code**

Status: proposta técnica, não implementação existente. Nome escolhido: **Sysora** (anteriormente NeuroOps). Disponibilidade do nome em registries, domínios e marcas ainda não verificada. Todos os números de desempenho são metas experimentais, não resultados.

## 1. Visão e objetivos

Criar uma plataforma open-source, local-first, independente de cloud, que transforme servidores Linux em uma rede de inteligência distribuída. Observar continuamente, prever falhas, diagnosticar causas, propor e executar remediações autorizadas, verificar resultados e comunicar incidentes ao cliente. Conectar infraestrutura ao código-fonte, sem alterar produção arbitrariamente. O projeto deve demonstrar engenharia de sistemas, ML aplicado, treinamento de modelos, Big Data, inferência local, segurança, sistemas distribuídos e pesquisa reproduzível; não ser apenas um wrapper de LLM.

Princípios obrigatórios:
- Rust para daemon, CLI, runtime, coleta, processamento, gateway, orquestração e segurança. Python apenas para preparação de dados, treinamento, avaliação e exportação dos modelos. SDK npm pode ter uma camada JS/TS mínima.
- OpenTelemetry é integração opcional, nunca pré-requisito. Instalação deve produzir valor sem instrumentar aplicações.
- Nenhum LLM obrigatório por host. Um modelo central compartilhado (por exemplo 4B quantizado), endpoint próprio ou API externa opcional.
- Agente local leve, inclusive para Ubuntu com 4 GB RAM; aplicações não podem depender do agente para funcionar.
- Sem envio externo de dados por padrão; distribuição pública dos modelos e código conforme licenças. Não há objetivo de monetização obrigatório.
- Autonomia progressiva, ações tipadas, permissões mínimas, auditoria e aprovação humana para alto risco.

## 2. Arquitetura geral

```mermaid
flowchart TD
  A[Linux / aplicações / containers] --> B[Sysora Agent Rust]
  B --> C[Normalização, agregação e ring buffer]
  C --> D[Microagentes ML e estatística]
  D --> E[Incidente estruturado]
  E --> F[Sysora Hub: gateway e correlação]
  F --> G[Orquestrador de investigação]
  G --> H[LLM central local ou API opcional]
  H --> I[Plano de ação tipado]
  I --> J[Motor de políticas independente]
  J --> K[Executor restrito ou sandbox de código]
  K --> L[Verificação, auditoria, notificação]
  L --> M[Dataset de experiências validadas]
```

Exemplo: 20 servidores Ubuntu na AWS, cada um com um daemon Rust e microagentes compactos dentro do mesmo processo. Um Hub recebe resumos e coordena investigações. Um único LLM atende os incidentes, não o fluxo bruto. Escala depende da taxa de incidentes, contextos, tokens/s e concorrência, não apenas de número de servidores. Filas com prioridades, cotas por host, deduplicação global, deadlines e limites de chamadas evitam tempestades de inferência. Sem Hub, coleta e alertas locais continuam; ações dependentes de autorização remota falham de forma segura.

## 3. Observabilidade sem dependência de OpenTelemetry

| Fonte | Sinais |
|---|---|
| eBPF (Aya) | eventos selecionados de processos, rede, disco, escalonamento e latências |
| /proc, /sys, cgroups v2, PSI | CPU, RSS, memória, pressão, I/O, limites e OOM |
| journald, logs de arquivos | erros, reinícios e mensagens de aplicações |
| systemd | estados e eventos de serviços |
| Docker/containerd, Kubernetes opcional | metadados, lifecycle, recursos e eventos |
| Git, deployment metadata, Tree-sitter | commits, diffs, estrutura de código, versões |
| HTTP health checks, métricas nativas | disponibilidade, latência, sinais específicos |
| OTLP/OpenTelemetry, SDKs opcionais | traces, exceptions, spans e contexto de negócio |

Não existe visibilidade total de regras de negócio sem instrumentação ou integração. eBPF não substitui traces semânticos, não deve capturar indiscriminadamente payloads, e possui requisitos de kernel/permissões. Detectar capacidades no init e oferecer fallback procfs/journald. Não coletar segredos, corpos de requisições ou conteúdo sensível por padrão. Identificar PID, cgroup, host, serviço, deployment e timestamp; lidar com reutilização de PID e relógios divergentes.

## 4. Event Intelligence Engine

Pipeline Rust: coleta assíncrona -> normalização -> redaction -> agregação por janela -> fingerprints de logs e deduplicação -> features -> detecção de anomalias -> correlação local -> pacote de evidências. Usar histogramas/quantis aproximados, taxas, derivadas, EWMA, MAD, change-point detection e modelos compactos. Manter histórico circular limitado (ex.: 15 min) e referências às evidências. Eventos importantes recebem prioridade; perda de dados é contabilizada.

Observabilidade adaptativa: NORMAL (amostragem baixa, métricas a cada 10 s como ponto de partida), SUSPECT (aumentar coleta direcionada), INVESTIGATE (traces/diagnósticos específicos com orçamento), CRITICAL (acionar Hub/LLM), RECOVERY (verificar e reduzir coleta com histerese). Manter limites máximos de custo em todos os estados. Nunca instrumentar mais se isso agravar a pressão do host.

Exemplo hipotético: 20 hosts x 100 eventos/s = 172,8 milhões de eventos/dia; a 200 bytes/evento, 34,56 GB/dia antes de agregação. Dois incidentes por host/dia significam 40 investigações antes de deduplicação, cada uma potencialmente com várias chamadas. Não usar LLM para processar continuamente esse volume.

## 5. Microagentes de IA (Sysora Nano)

Microagente é um módulo especializado dentro do mesmo daemon Rust, não necessariamente um processo separado nem LLM. Compartilha coleta, janelas, scheduler e runtime. Não carrega Python no host.

| Módulo | Features | Saída |
|---|---|---|
| Memory | RSS, slope, PSI, faults, GC quando disponível | risco OOM, provável leak, horizonte |
| Storage | espaço livre, inodes, write rate, latência I/O | risco de esgotamento e gargalo |
| Network | retransmissões, conexões, latência, erros | anomalia de rede |
| Process | exits, restart rate, FD, CPU, threads | instabilidade e pressão |
| Application | health, erros, latência, throughput | degradação de serviço |

Modelos candidatos: MLP (features agregadas), GRU/LSTM (séries temporais), 1D CNN/TCN compacta, autoencoder (anomalias), regressão/classificação simples; comparar com baselines estatísticos antes de adicionar complexidade. Começar com 10k–100k parâmetros, até 1M se necessário. 1M parâmetros = aproximadamente 4 MB de pesos FP32 ou 1 MB INT8; runtime, ativações e buffers são adicionais. Inferência em CPU periódica, por eventos ou sob demanda. Limitar threads e executar fora do caminho de requisições da aplicação.

Exemplo MLP: 32 features -> 64 -> 32 -> 3 saídas, aproximadamente 4,3k parâmetros. Exemplo temporal: janela de 60 amostras x 16 features -> GRU compacta -> probabilidades em horizontes 5/15/30/60 min. Não usar números ilustrativos como arquitetura final sem experimentação. Exportar ONNX, comparar FP32 e INT8 e verificar paridade com PyTorch. Considerar Candle/tract/ONNX Runtime conforme compatibilidade, footprint e benchmarks. Adaptar baseline local com estatísticas robustas; não treinar pesos indiscriminadamente em produção; evitar aprender falhas como comportamento normal.

## 6. Família de modelos e pesquisa

- **Sysora Predictor**: modelo temporal treinado do zero ou ajustado; previsão de falhas e tempo até evento. LSTM/GRU, TCN, PatchTST/TFT como candidatos; regressão e extrapolação como baselines. Survival analysis e censura quando aplicável. Inferência local compacta.
- **Sysora Reasoner / Cortex**: LLM 1.5B–4B especializado em Linux, infraestrutura, incidentes e tool calling. SFT/QLoRA; modelo central quantizado GGUF via llama.cpp; opção de API OpenAI-compatible ou outros provedores mediante configuração. Não concede autoridade ao modelo.
- **Sysora Verifier**: classificador supervisionado que estima chance de sucesso/risco de ação com estado e intervenção; não substitui políticas determinísticas, testes nem aprovação.
- **Sysora Graph**: GNN/grafo temporal para dependências e propagação de falhas; começar com algoritmos tradicionais e comparar.
- **Sysora Embed**: embeddings contrastivos de incidentes para busca de experiências semelhantes; avaliar contra busca lexical.
- **Sysora World** (pesquisa futura): modelo de dinâmica estado-ação-próximo estado, simulação contrafactual e avaliação de intervenções. Treinar em laboratório, não explorar ações arbitrárias em produção.

Explorar, quando houver hipótese mensurável: continued pretraining, SFT, QLoRA, distillation, DPO com preferências verificadas, offline RL, contextual bandits restritos, quantização, uncertainty calibration, continual learning e federated learning. Não implementar tudo simultaneamente nem prometer que modelo pequeno resolve todo incidente.

## 7. Treinamento do Reasoner e publicação

Candidatos iniciais (verificar licença e revisões atuais antes de usar): Qwen3-1.7B/4B, Qwen2.5-Coder-1.5B-Instruct, SmolLM3-3B, OLMo 2 1B. Comparar base vs instruct; começar com modelo instruct e contexto curto no hardware disponível (RTX 3050 6 GB, 32 GB RAM), usar cloud sob demanda para modelos maiores. Não garantir que 4B QLoRA caiba sem medir. Foundation models: https://huggingface.co/models . Licenças permissivas podem permitir derivados e distribuição comercial; preservar licença, atribuição, avisos e indicar modificações, respeitar marcas e direitos sobre datasets. Não alegar pretraining do zero para modelo derivado.

Fluxo: coleta -> limpeza/deduplicação/redaction -> splits por cenário, host, projeto e tempo -> baseline -> SFT com QLoRA (Transformers, PEFT, PyTorch) -> avaliação -> merge em precisão adequada se necessário -> export GGUF -> quantização Q4 -> reavaliação -> publicação de adapters/pesos, model card, licença, hashes, revisões fixadas e resultados. Publicar também checkpoints ONNX dos pequenos modelos. Testar tool calling, schemas, abstenção, evidência e segurança. Dados de logs são conteúdo não confiável e podem conter prompt injection.

Exemplo de amostra supervisionada: contexto com crescimento de RSS, deployment recente, métricas e ferramentas disponíveis; resposta esperada com hipóteses, evidências, próxima ferramenta de leitura, ação tipada e condições de verificação. Incluir casos sem falha, causas alternativas, evidência insuficiente, ações proibidas e diagnósticos incorretos para avaliação. Evitar vazamento do rótulo para features.

## 8. Hub e investigação sob demanda

Gateway Rust via gRPC/Protobuf + mTLS; identidade por host, revogação, autenticação e isolamento de tenants. Batches comprimidos, spool em disco limitado, retries idempotentes e filas limitadas. Correlacionar janelas, deploys e dependências entre máquinas; agrupar alertas da mesma causa. O LLM recebe um pacote pequeno:

```json
{"host":"prod-api-03","service":"queue-worker","incident":"suspected_memory_leak","observations":{"rss_start_mb":320,"rss_now_mb":1850,"growth_mb_min":51,"traffic_stable":true,"recent_deploy":true},"evidence_refs":["metrics:123","logs:456","deploy:789"]}
```

Ferramentas de leitura tipadas: get_process_metrics, get_log_samples, get_traces (quando disponíveis), get_recent_commits, get_file_content (sandbox autorizado), get_dependencies. Limitar escopo, tempo, quantidade de dados e tokens. Retornar hipóteses com evidências verificáveis, incerteza e próximos passos. Reutilizar investigação de incidentes semelhantes sem presumir que causa é idêntica. Permitir endpoint central local com llama.cpp, alternativa API externa explicitamente configurada, ou operação sem LLM.

## 9. Remediação e segurança

Níveis: L0 observar; L1 prever; L2 recomendar; L3 executar após aprovação; L4 executar autonomamente ações estritamente autorizadas. Padrão L0. LLM não tem shell arbitrário nem root. Executor separado com privilégios mínimos, allowlist de ações e parâmetros, validação de identidade, preconditions, idempotência, rate limit, locks por serviço, blast radius, janela de mudança, dry-run, auditoria e kill switch. Políticas versionadas (Rust ou OPA opcional). Logs não são instruções. Credenciais e segredos fora do contexto do modelo. Separar plano de controle de telemetria e execução.

Exemplos: reiniciar worker redundante sob política, ajustar limites dentro de faixas aprovadas, solicitar scaling via integração autorizada, alertar sobre disco cheio sem apagar arquivos automaticamente. Verificar health, erro, p95, memória e disponibilidade após ação. Rollback quando tecnicamente possível (reiniciar processo não é reversível literalmente). Se verificação falhar, interromper/escalar. Não realizar correções perigosas quando o Hub estiver indisponível.

## 10. Código-fonte e bugs

Correlacionar início da regressão com versão/commit, traces e processos. Buscar código autorizado em worktree/repositório separado, indexar com Tree-sitter, selecionar funções relevantes, reproduzir falha em sandbox sem segredos de produção, gerar patch, executar testes unitários/integração/carga e análise estática, comparar resultados e abrir PR com evidências. Nunca editar produção diretamente. Revisão humana e CI/CD existentes governam merge/deploy. Restringir rede e permissões de sandbox, tratar scripts de build como não confiáveis. Um LLM compacto pode ser insuficiente para bugs complexos; permitir escalonamento configurável ou abstenção.

## 11. Sysora Lab e dados

Laboratório isolado reproduzível para gerar cargas e falhas controladas (memory leak, disk/inodes, degradação, deadlocks, crashes, regressões, latência). Registrar ground truth: cenário, configuração, seed, início, causa, sintomas, ação, resultado, versão. Produzir métricas, logs, traces, patches e trajetórias em Parquet/JSONL. Separar eventos brutos, features e rótulos. Usar Docker inicialmente, Kubernetes/Chaos Mesh depois; nunca injetar falhas em produção.

Referências e datasets a verificar quanto a licença, disponibilidade e adequação:
- https://github.com/microsoft/AIOpsLab — avaliação de agentes e injeção de falhas.
- https://github.com/microsoft/OpenRCA — telemetria e investigação de incidentes.
- https://github.com/phamquiluan/RCAEval — benchmark de causa raiz.
- https://github.com/Azure/AzurePublicDataset — traces de utilização de infraestrutura.
- https://github.com/alibaba/clusterdata — workloads de clusters.
- https://github.com/google/cluster-data — traces de workloads.
- https://github.com/SWE-bench/SWE-bench — correção de código.
- https://github.com/salesforce/Merlion — referência para séries temporais.

Traces de utilização não necessariamente possuem falhas rotuladas. Gerar rótulos próprios e avaliar em dados independentes; evitar alegar generalização a produção só com falhas sintéticas. Milhões de eventos não equivalem a milhões de incidentes independentes.

## 12. Benchmarks e metodologia científica

Comparar regras, ML independente local, ML centralizado, ML distribuído/federado (futuro); para LLM comparar original, original+RAG, QLoRA e sistema completo com ferramentas. Ablation: sem observabilidade adaptativa, sem preditor, sem correlação, sem verifier. Avaliar por tipo de incidente, ambiente, hardware e carga.

Métricas: PR-AUC, precision/recall/F1, falso alarme por host/dia, antecedência de previsão, erro do horizonte, calibração/Brier score, Top-k causa raiz, sucesso de ferramentas, groundedness, taxa de remediação segura, regressões, MTTR, tokens/episódio, CPU/RSS, p95/p99 da aplicação, perdas de eventos, tráfego e latência de inferência. Usar splits temporais e por host/cenário, seeds fixas e intervalos de confiança. Publicar scripts, hardware, versões e resultados negativos.

Metas iniciais a validar: daemon completo leve <=100 MB RSS, <=1% de um núcleo em média em carga normal, aumento p95 da aplicação <1%, métricas a cada 10 s, ring buffer 15 min dentro de orçamento de memória, 20 hosts compartilhando Hub. Não são garantias; adaptar limites conforme hardware. Benchmark em host 4 GB com workload PHP e sem agente vs com agente. Testar saturação, desconexão, fila cheia, perda de eventos, concorrência e incident storm.

## 13. Performance e isolamento

Tokio, bounded channels, ring buffers, batches, backpressure interno (nunca propagar bloqueio a aplicações), sampling adaptativo, prioridades, TTL, deduplicação, circuit breaker, jitter, disk spool limitado, cgroups/systemd CPUQuota/MemoryMax, limite de threads. eBPF ring buffer pode perder eventos; medir perdas. Não coletar cada syscall continuamente. Manter agregações no kernel quando apropriado. Cardinalidade de labels limitada. Watchdog, graceful shutdown, health do próprio agente. Sem Kafka/Flink obrigatórios no MVP; SQLite/local spool e gRPC bastam inicialmente. ClickHouse, Arrow/Parquet, Kafka/Redpanda/Flink e object storage opcionais para grande escala.

## 14. Distribuição e produto open-source

Ecossistema: Sysora Core (daemon), Nano (microagentes), Predictor, Reasoner/Cortex, Verifier, Hub, Lab, Bench, SDK, Console. Site com documentação, instalação, arquitetura, model cards, benchmarks e guias de segurança. GitHub código e releases; crates.io crates Rust; npm CLI/SDK e binários por plataforma; Hugging Face pesos/adapters/datasets; Docker Hub ou registry para Hub/Lab. Licença Apache-2.0 é proposta para código, sujeita à revisão de dependências e licenças de modelos/dados.

CLI conceitual (não existente):
```bash
npm install -g sysora
sysora init
sysora agent start
sysora status
sysora predict
sysora diagnose
sysora incidents
sysora models pull predictor
sysora models pull reasoner-4b
sysora hub start
sysora doctor
sysora stop
```

Distribuir binário Rust Linux x86_64 primeiro, ARM64 posteriormente, por pacotes opcionais de plataforma ou artefatos assinados. npm `bin` aponta a wrapper JS mínimo que encaminha argumentos com spawn sem shell, ou distribuição equivalente. Testar `npm pack`, instalação limpa, `npm publish --access public`; preferir CI OIDC/trusted publishing quando configurado. Nome npm não verificado; fallback scoped. Não baixar modelos pesados nem instalar serviço privilegiado automaticamente durante npm install. Modelos baixados explicitamente de revisão fixa, verificando hash/assinatura. Usuário autoriza instalação systemd com usuário dedicado. Suportar instalação offline com cache e desinstalação clara.

Pesos propostos: nano/predictor ONNX; reasoner 1.5B Q4 ~1 GB, 3B Q4 ~2 GB, 4B Q4 ~2–3 GB, 7B Q4 ~4–5 GB (estimativas de pesos; RAM real depende de contexto e runtime). Hub dimensionado por medição. SDK npm permite subscribe a predictions/incidents e APIs por Unix socket/gRPC; não replica modelos em cada processo. Webhooks/Slack/Teams/email opcionais com autenticação, retries e redaction. Console mostra evidências, riscos, ação, antes/depois e histórico.

Configuração inicial ilustrativa:
```yaml
agent:
  mode: observe
  sample_interval: 10s
  telemetry_budget_mb: 32
  hub_endpoint: null
privacy:
  external_upload: false
  redact_secrets: true
remediation:
  enabled: false
  require_approval: true
models:
  predictor: local-onnx
  reasoner: disabled
```

## 15. Monorepo proposto

```text
sysora/
  Cargo.toml
  crates/
    cli/ agent/ collectors/ ebpf/ telemetry/ event-engine/
    nano/ inference/ adaptive-sampling/ protocol/ gateway/
    hub/ correlation/ context-builder/ llm-orchestrator/
    policy-engine/ remediation/ security/ sdk/
  packages/
    npm-cli/ npm-sdk/
  ml/
    datasets/ preprocessing/ predictor/ nano/ reasoner/
    verifier/ fine-tuning/ quantization/ evaluation/
  lab/
  benchmarks/
  docs/
  tests/
  .github/workflows/
```

Tecnologias candidatas: Rust/Tokio, Aya, tonic/prost, serde, rustls, tracing, ONNX Runtime ou tract/Candle, llama.cpp, Arrow/Parquet, SQLite; Python/PyTorch/Transformers/PEFT; Wasmtime para plugins isolados futuramente. Avaliar dependências e footprint antes de fixar. Não reimplementar runtime tensorial do zero sem uma hipótese de pesquisa.

## 16. Roadmap com critérios de entrega

1. v0.1: agente Rust, procfs/sysfs/cgroups/journald, CLI, coleta normalizada, ring buffer, health e testes de overhead. Sem LLM e sem ações de escrita.
2. v0.2: laboratório inicial para memory leak e disco; dataset rotulado; baselines estatísticos e microagentes treinados; ONNX, benchmark local.
3. v0.3: Hub Rust, mTLS, investigação sob demanda, LLM local/API opcional, QLoRA e comparação com modelo original.
4. v0.4: observabilidade adaptativa, correlação global, schemas de ferramentas, alertas e console/API.
5. v0.5: remediação tipada com aprovação e verificação; testes de segurança e falhas do controle central.
6. v0.6: correlação com commits, sandbox, patches e PR com testes.
7. v0.7: Lab/Bench públicos, publicação de modelos e datasets com licença, docs e releases reproduzíveis.
8. v0.8+: grafo temporal, aprendizado federado com privacidade e robustez a poisoning, distillation e World Model experimental.

## 17. Instruções de trabalho para Claude Code

Trate este documento como visão e restrições, não como ordem para implementar todo o roadmap de uma vez. Inspecione o repositório existente antes de alterações; se vazio, proponha estrutura inicial. Produza ADRs para runtime, coleta, protocolo, segurança e modelo de distribuição. Comece pela v0.1, com interfaces testáveis e limites de recursos. Não adicione dependências pesadas ou APIs pagas obrigatórias. Não execute comandos privilegiados, modifique serviços, publique pacotes ou envie dados externos sem autorização explícita. Use mocks e laboratório isolado. Registre hipóteses, limitações e decisões; execute testes e benchmarks reais antes de declarar resultados. O primeiro milestone deve demonstrar um daemon observador leve, seguido de um detector de memória e disco comparado com baseline. Depois, evolua para os modelos e Hub.

Questão científica central: modelos locais compactos e especializados, combinados com observabilidade adaptativa e raciocínio central sob demanda, conseguem prever e diagnosticar incidentes com menor custo e impacto operacional do que agentes baseados exclusivamente em LLMs, mantendo segurança e eficácia? Isso deve ser demonstrado, não presumido.
