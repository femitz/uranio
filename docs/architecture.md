# Arquitetura do Compilador Uranio

Este documento define a arquitetura interna do compilador **Uranio** em Rust, com foco especial na separação limpa de fases, no **MIR (Mid-level Intermediate Representation)** que sustenta o **Borrow Checker NLL** e na futura integração com o backend nativo **Cranelift (JIT + AOT)**.

---

## 1. Visão Geral do Pipeline

```text
  arquivo.ura
       │
       ▼
  ┌─────────────────────┐
  │ 1. Lexer            │  &str ─▶ Vec<Token> (com Span byte-offset)
  └─────────┬───────────┘
            ▼
  ┌─────────────────────┐
  │ 2. Parser (Pratt)   │  Tokens ─▶ AST (com Span em cada nó + recuperação de erros)
  └─────────┬───────────┘
            ▼
  ┌─────────────────────┐
  │ 3. HIR & TypeCheck  │  Resolução de nomes, inferência local, checagem de tipos,
  └─────────┬───────────┘  exaustividade de `match`, resolução de métodos/auto-deref
            ▼
  ┌─────────────────────┐
  │ 4. MIR Lowering     │  HIR tipado ─▶ Grafo de Fluxo de Controle (BasicBlocks)
  └─────────┬───────────┘
            ▼
  ┌─────────────────────┐
  │ 5. Borrow Checker   │  Move analysis + Liveness + Regiões NLL + Conflitos (&/&mut)
  │    & Drop Elab.     │  + Inserção de `Drop` (e drop flags se move condicional)
  └─────────┬───────────┘
            ▼
  ┌─────────────────────┐
  │ 6. Cranelift        │  MIR verificado ─▶ Cranelift IR ─▶ Código de Máquina
  │    (Fase 4)         │  • `uranio run` (JIT)
  └─────────────────────┘  • `uranio build` (Objeto .o + link com runtime nativo)
```

> **Princípio de design:** Toda fase emite diagnósticos estruturados (`Diagnostic`) com `Span` exato, renderizados pela engine de diagnósticos com `ariadne`. O Borrow Checker **nunca** roda sobre a AST diretamente — ele opera exclusivamente sobre o **MIR**, onde o fluxo de controle (ramificações, loops, retornos antecipados e temporários) já é 100% explícito.

---

## 2. Estrutura do Projeto (Rust)

Começamos com um único pacote Cargo bem modularizado (ou promovemos para Cargo workspace se crescer), mantendo fronteiras rígidas entre módulos:

```text
uranio/
├── Cargo.toml
├── docs/
│   ├── spec.md              # Especificação formal da linguagem v0.1
│   └── architecture.md      # Este documento
├── examples/                # Programas .ura válidos e inválidos (para testes/demo)
│   ├── counter.ura
│   ├── fibonacci.ura
│   └── errors/
│       ├── use_after_move.ura
│       └── borrow_conflict.ura
└── src/
    ├── main.rs              # CLI (`uranio check`, `dump-ast`, `dump-mir`, futuro `run`/`build`)
    ├── lib.rs               # API de biblioteca (driver do compilador)
    ├── span.rs              # `Span { start, end, file_id }` e `SourceMap`
    ├── diagnostics/         # `Diagnostic`, códigos `E0xxx`, renderização com `ariadne`
    ├── lexer/               # Tokenização manual sem geradores
    ├── ast/                 # Definições da AST + pretty printer
    ├── parser/              # Recursive Descent + Pratt Parser (expressões)
    ├── types/               # Sistema de tipos (`TypeId`, interning, `Copy` vs `Move`)
    ├── sema/                # Name Resolution + Type Checker + Match Exhaustiveness
    ├── mir/
    │   ├── mod.rs           # Definição de `Body`, `BasicBlock`, `Place`, `Statement`, `Terminator`
    │   ├── lower.rs         # HIR tipado ─▶ MIR (CFG)
    │   └── pretty.rs        # Impressão legível do MIR (`uranio dump-mir`)
    ├── borrowck/
    │   ├── mod.rs           # Orquestrador do Borrow Checker
    │   ├── move_check.rs    # Rastreamento de inicialização, moves e partial moves
    │   ├── liveness.rs      # Análise dataflow de liveness de locais/referências
    │   ├── nll.rs           # Empréstimos (`Loan`), restrições de região, conflitos `&`/`&mut`
    │   └── drop_elab.rs     # Drop elaboration (LIFO + drop flags condicionais)
    └── codegen/             # (Fase 4) Tradução MIR ─▶ Cranelift IR (JIT + AOT)
```

### Dependências Iniciais Recomendadas
* **`ariadne`**: renderização de erros multi-span coloridos (estilo `rustc`) com setas, notas e sugestões.
* **`clap`** (derive): interface de CLI limpa (`uranio check file.ura`, `--emit mir`, etc.).
* **`insta`** (dev-dependency): testes de snapshot para AST, MIR e saída exata de diagnósticos de erro!
* **`cranelift-codegen` / `cranelift-frontend` / `cranelift-jit` / `cranelift-object`** *(adicionadas na Fase 4)*.

---

## 3. Design do MIR (Mid-level Intermediate Representation)

O MIR é a peça central do compilador. Ele reduz toda a riqueza sintática do `.ura` (loops, `if` como expressão, `match`, auto-deref, temporários) em um **Grafo de Fluxo de Controle (CFG)** simples de analisar e trivial de traduzir para Cranelift depois.

### 3.1 Conceitos Fundamentais

```rust
pub struct Body {
    pub locals: Vec<LocalDecl>,         // _0 = retorno, _1..=N = args, _N+1.. = vars/temps
    pub basic_blocks: Vec<BasicBlockData>,
}

pub struct LocalDecl {
    pub ty: TypeId,
    pub mutability: Mutability,         // Const | Let
    pub name: Option<String>,           // Some("counter") ou None para temporários
    pub span: Span,
}

/// Um endereço/caminho de memória: ex. `_1`, `_1.0`, `(*_2).1`
pub struct Place {
    pub local: LocalId,
    pub projection: Vec<PlaceElem>,
}

pub enum PlaceElem {
    Deref,                              // *place
    Field(usize),                       // place.field_idx
    Downcast(usize),                    // variante específica de enum após `match`
}
```

### 3.2 Operandos, Rvalues, Statements e Terminators

```rust
pub enum Operand {
    Copy(Place),                        // Leitura de tipo `Copy`
    Move(Place),                        // Transferência de posse (tipo `Move`)
    Const(ConstValue),                  // Literal (int, float, bool, char, string, void)
}

pub enum Rvalue {
    Use(Operand),
    Ref { kind: BorrowKind, place: Place },  // &place ou &mut place
    UnaryOp(UnaryOp, Operand),
    BinaryOp(BinaryOp, Operand, Operand),
    Aggregate(AggregateKind, Vec<Operand>),  // Struct / Enum variant
    Discriminant(Place),                     // Tag do enum para `match`
    Cast(Operand, TypeId),
}

pub enum StatementKind {
    Assign(Place, Rvalue),              // place = rvalue
    StorageLive(LocalId),               // Início do escopo léxico de uma local
    StorageDead(LocalId),               // Fim do escopo léxico (para detectar dangling refs)
    Nop,
}

pub enum TerminatorKind {
    Goto { target: BasicBlockId },
    SwitchInt { discr: Operand, targets: Vec<(u128, BasicBlockId)>, otherwise: BasicBlockId },
    Call { func: FunctionId, args: Vec<Operand>, destination: Place, target: BasicBlockId },
    Drop { place: Place, target: BasicBlockId },
    Return,
    Unreachable,
}
```

---

## 4. Algoritmo do Borrow Checker NLL (Fase 3)

O verificador roda sobre cada `mir::Body` em 4 passos bem definidos:

### Passo 1 — Análise de Moves e Inicialização (`move_check.rs`)
* Mantém um mapa de *Move Paths* (cada variável e seus campos de struct) e faz análise dataflow *forward* no CFG:
  * **MaybeUninitialized** (pelo menos um caminho moveu ou não inicializou)
  * **MaybeInitialized** (pelo menos um caminho mantém inicializado — usado depois para *drop flags*)
* Ao encontrar `Operand::Move(place)` ou `Operand::Copy(place)` ou `Rvalue::Ref { place }`:
  * Verifica se `place` (ou qualquer prefixo/filho) está em `MaybeUninitialized` → emite **`E0301`** apontando o span do `move` anterior e o span do uso atual!

### Passo 2 — Liveness de Locais e Referências (`liveness.rs`)
* Análise dataflow *backward* padrão de compiladores:
  * `live_in[p] = use[p] ∪ (live_out[p] \ def[p])`
* Determina exatamente em quais pontos `(bb, stmt_idx)` cada local que contém uma referência (`&T` ou `&mut T`) ainda será lida no futuro.

### Passo 3 — Regiões NLL e Verificação de Empréstimos (`nll.rs`)
1. Coleta todos os empréstimos (`LoanId`) gerados por `Rvalue::Ref { kind, place }` no MIR, guardando:
   * `kind`: `Shared` (`&`) ou `Mut` (`&mut`)
   * `borrowed_place`: caminho emprestado
   * `issued_at`: ponto `(bb, stmt_idx)` e `Span`
   * `region`: conjunto de pontos do CFG onde o empréstimo está ativo
2. Propaga restrições de região (*subset constraints*):
   * Se `r1 = &x`, a região de `r1` contém o empréstimo de `x`.
   * Se `r2 = r1` ou `r2 = &*r1` (*reborrow*), a região de `r1` deve conter a região de `r2` (`R(r1) ⊇ R(r2)`).
   * Uma região contém todos os pontos onde sua referência está **viva** (calculado no Passo 2).
   * Resolve por ponto fixo (*fixed-point worklist*) sobre o CFG.
3. **Verificação de conflitos em cada ponto `p`:**
   * **Acesso de escrita / `move` / `&mut Q`:** conflita com *qualquer* empréstimo ativo `L` cujo caminho sobreponha `Q` → **`E0302`** ou **`E0303`**.
   * **Acesso de leitura / `&Q`:** conflita com qualquer empréstimo **mutável** ativo `L` cujo caminho sobreponha `Q` → **`E0302`**.
   * **`StorageDead(local)` (fim de escopo de uma variável emprestada):** se ainda existe empréstimo ativo apontando para `local` (ou escapando no `Return`), emite **`E0304` (dangling reference)**.
   * **Checagem de mutabilidade:** `&mut place` exige que a raiz de `place` seja mutável (`let` ou deref de `&mut`) → **`E0305`**.

### Passo 4 — Drop Elaboration (`drop_elab.rs`)
* Insere `TerminatorKind::Drop` nos pontos de saída de escopo (ordem LIFO) e antes de sobrescritas de locais mutáveis já inicializados.
* Usa os conjuntos `MaybeInitialized` e `MaybeUninitialized` do Passo 1:
  * **Definitivamente inicializado** → emite `Drop` incondicional.
  * **Definitivamente movido** → omite `Drop`.
  * **Movido em apenas um ramo (`if`)** → cria flag booleana local na stack e emite `Drop` condicional.

---

## 5. Plano de Fases e Critérios de Conclusão

| Fase | Entregáveis | Critério de Pronto ("Done") |
|---|---|---|
| **Fase 0** *(Atual)* | `docs/spec.md`, `docs/architecture.md`, `examples/*.ura` | Especificação e arquitetura aprovadas |
| **Fase 1: Frontend** | Cargo project, `Span`/`SourceMap`, `Diagnostics` (`ariadne`), `Lexer`, `Parser` (Pratt), `AST` + `uranio dump-ast` | Parseia todos os arquivos em `examples/` + testes unitários/snapshot de erros léxicos e sintáticos |
| **Fase 2: Semântica** | `TypeId`, Name Resolution, Type Checker (inferência local, structs, enums, impl, auto-deref, match exaustivo) + `uranio check` | Valida tipos de todos os exemplos + testes para erros `E02xx` |
| **Fase 3: MIR & Borrow Checker** | MIR Lowering + `uranio dump-mir` + Move Check + Liveness + NLL Borrow Checker + Drop Elaboration | `counter.ura` (NLL) passa limpo; `use_after_move.ura`, `borrow_conflict.ura`, partial moves, dangling refs e mutação de `const` falham com diagnósticos `ariadne` precisos |
| **Fase 4: Cranelift Native** | Runtime mínimo em Rust (`string`, `print`, `alloc`/`free`), MIR → Cranelift IR, `uranio run` (JIT) e `uranio build` (AOT) | `fibonacci.ura` e `counter.ura` compilam e executam em código de máquina nativo |
