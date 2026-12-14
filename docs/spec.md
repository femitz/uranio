# Especificação da Linguagem Uranio (v0.1)

> **Extensão de arquivo:** `.ura`  
> **Modelo de execução:** Compilação nativa via Cranelift (JIT + AOT)  
> **Tipagem:** Estática com inferência local  
> **Gerenciamento de memória:** Ownership + Borrow Checker NLL (Non-Lexical Lifetimes)

---

## 1. Visão Geral e Filosofia

**Uranio** é uma linguagem de programação compilada, estaticamente tipada e focada em **alta performance** e **segurança de memória sem Garbage Collector**.

Princípios centrais da v0.1:
1. **Zero-cost abstractions:** primitivos e `struct`s vivem na stack; memória alocada na heap (`string` e coleções) é liberada de forma determinística pelo compilador (`drop`) ao final do escopo do seu dono.
2. **Sintaxe limpa e inequívoca:** palavras-chave em inglês, blocos delimitados por `{ }`, ponto-e-vírgula obrigatório (`;`), e expressões de bloco retornando o valor da última expressão omitindo `;`.
3. **Sem herança de classes:** composição via `struct`, tipos algébricos via `enum` (ADTs), blocos `impl` para métodos e `match` exaustivo.
4. **Diagnósticos de primeira classe:** todo erro de sintaxe, tipo, ownership ou empréstimo aponta exatamente para os spans envolvidos (origem da declaração, ponto de `move`, ponto de empréstimo e ponto de conflito).

---

## 2. Estrutura Léxica

### 2.1 Espaços e Comentários
* Espaços em branco (`' '`, `'\t'`, `'\r'`, `'\n'`) separam tokens e não são significativos.
* Comentário de linha: `// até o fim da linha`
* Comentário de bloco (suporta aninhamento): `/* ... /* aninhado */ ... */`

### 2.2 Palavras-chave Reservadas

| Categoria | Palavras-chave |
|---|---|
| **Declarações** | `fun`, `const`, `let`, `struct`, `enum`, `impl`, `mod`, `import`, `pub` |
| **Ownership / Referências** | `mut`, `self`, `Self` |
| **Controle de fluxo** | `if`, `else`, `match`, `while`, `loop`, `for`, `in`, `break`, `continue`, `return` |
| **Tipos primitivos** | `i8`, `i16`, `i32`, `i64`, `int`, `u8`, `u16`, `u32`, `u64`, `usize`, `f32`, `f64`, `float`, `bool`, `char`, `string`, `void` |
| **Literais** | `true`, `false` |

> **Nota sobre `const` e `let`:**
> * `const` declara uma vinculação **imutável** (no nível de módulo, atua como constante avaliada em tempo de compilação; dentro de funções, atua como variável local imutável).
> * `let` declara uma variável local **mutável**.

### 2.3 Identificadores
* Regex: `[a-zA-Z_][a-zA-Z0-9_]*` (exceto palavras-chave reservadas).
* Convenções recomendadas:
  * `snake_case` para funções, variáveis, campos e módulos.
  * `PascalCase` para `struct`, `enum` e variantes de `enum`.
  * `SCREAMING_SNAKE_CASE` para constantes de módulo.

### 2.4 Literais
* **Inteiros:** `42`, `1_000_000`, `0xFF`, `0b1010`, `0o755`, com sufixo opcional de tipo (`42i32`, `10u64`). Sem sufixo, o padrão inferido é `i64` (ou o tipo inteiro esperado pelo contexto).
* **Ponto flutuante:** `3.14`, `1e-5`, `2.5f32`. Sem sufixo, o padrão é `f64`.
* **Booleanos:** `true`, `false`.
* **Caracteres:** `'a'`, `'\n'`, `'\''`, `'\\'` (valor Unicode escalar de 32 bits).
* **Strings:** `"texto com escapes \n \t \" \\"` (UTF-8 válido, tipo `string`).

### 2.5 Operadores e Delimitadores
* **Aritméticos:** `+`, `-`, `*`, `/`, `%`
* **Comparação:** `==`, `!=`, `<`, `<=`, `>`, `>=`
* **Lógicos:** `&&`, `||`, `!`
* **Bitwise:** `&`, `|`, `^`, `<<`, `>>`
* **Atribuição:** `=`, `+=`, `-=`, `*=`, `/=`, `%=`
* **Referência / Desreferência:** `&`, `&mut`, `*`
* **Acesso e caminhos:** `.`, `::`, `..`, `..=`
* **Pontuação:** `(`, `)`, `{`, `}`, `[`, `]`, `,`, `:`, `;`, `=>`, `_`

---

## 3. Gramática Formal (EBNF)

```ebnf
Program        := Item* EOF

Item           := Visibility? (FunctionDecl | StructDecl | EnumDecl | ImplBlock | ConstDecl | ImportDecl | ModDecl)
Visibility     := "pub"

ImportDecl     := "import" Path ";"
ModDecl        := "mod" Ident ( ";" | "{" Item* "}" )

ConstDecl      := "const" Ident ":" Type "=" Expr ";"

FunctionDecl   := "fun" Ident "(" ParamList? ")" ( ":" Type )? Block
ParamList      := Param ( "," Param )* ","?
Param          := SelfParam | Ident ":" Type
SelfParam      := "&" "mut"? "self" | "self"

StructDecl     := "struct" Ident "{" FieldList? "}"
FieldList      := Field ( "," Field )* ","?
Field          := Visibility? Ident ":" Type

EnumDecl       := "enum" Ident "{" VariantList? "}"
VariantList    := Variant ( "," Variant )* ","?
Variant        := Ident ( "(" TypeList? ")" | "{" FieldList? "}" )?

ImplBlock      := "impl" Ident "{" FunctionDecl* "}"

Type           := "&" "mut"? Type
                | Path
                | PrimitiveType

Block          := "{" Stmt* Expr? "}"

Stmt           := ConstStmt
                | LetStmt
                | ExprStmt
                | Item

ConstStmt      := "const" Ident ( ":" Type )? "=" Expr ";"
LetStmt        := "let" Ident ( ":" Type )? "=" Expr ";"
ExprStmt       := Expr ";"
                | ControlFlowExpr ";"?    (* if, match, while, loop, for, Block *)

Expr           := AssignExpr
                | ControlFlowExpr
                | ReturnExpr
                | BreakExpr
                | ContinueExpr

ReturnExpr     := "return" Expr?
BreakExpr      := "break" Expr?
ContinueExpr   := "continue"

ControlFlowExpr := IfExpr | MatchExpr | WhileExpr | LoopExpr | ForExpr | Block

IfExpr         := "if" Expr Block ( "else" ( IfExpr | Block ) )?
WhileExpr      := "while" Expr Block
LoopExpr       := "loop" Block
ForExpr        := "for" Ident "in" Expr Block

MatchExpr      := "match" Expr "{" MatchArm* "}"
MatchArm       := Pattern "=>" ( Expr "," | Block ","? )
Pattern        := "_"
                | Literal
                | Path ( "(" PatternList? ")" )?
                | Ident

AssignExpr     := LogicalOrExpr ( AssignOp AssignExpr )?
LogicalOrExpr  := LogicalAndExpr ( "||" LogicalAndExpr )*
LogicalAndExpr := EqualityExpr ( "&&" EqualityExpr )*
EqualityExpr   := CompareExpr ( ( "==" | "!=" ) CompareExpr )*
CompareExpr    := BitOrExpr ( ( "<" | "<=" | ">" | ">=" ) BitOrExpr )*
BitOrExpr      := BitXorExpr ( "|" BitXorExpr )*
BitXorExpr     := BitAndExpr ( "^" BitAndExpr )*
BitAndExpr     := ShiftExpr ( "&" ShiftExpr )*
ShiftExpr      := AddExpr ( ( "<<" | ">>" ) AddExpr )*
AddExpr        := MulExpr ( ( "+" | "-" ) MulExpr )*
MulExpr        := UnaryExpr ( ( "*" | "/" | "%" ) UnaryExpr )*
UnaryExpr      := ( "-" | "!" | "*" | "&" "mut"? ) UnaryExpr | PostfixExpr
PostfixExpr    := PrimaryExpr ( CallSuffix | FieldSuffix | IndexSuffix )*
CallSuffix     := "(" ArgList? ")"
FieldSuffix    := "." Ident
IndexSuffix    := "[" Expr "]"

PrimaryExpr    := Literal
                | Path ( "{" FieldInitList? "}" )?
                | "(" Expr ")"
                | Block
```

### 3.1 Precedência de Operadores (maior para menor)
1. Acesso a caminho (`::`), chamada `()`, acesso a campo `.`, índice `[]`
2. Unários: `-`, `!`, `*`, `&`, `&mut`
3. Multiplicativos: `*`, `/`, `%`
4. Aditivos: `+`, `-`
5. Deslocamento: `<<`, `>>`
6. Bitwise AND: `&`
7. Bitwise XOR: `^`
8. Bitwise OR: `|`
9. Comparação: `<`, `<=`, `>`, `>=`
10. Igualdade: `==`, `!=`
11. Lógico AND: `&&`
12. Lógico OR: `||`
13. Intervalo: `..`, `..=`
14. Atribuição: `=`, `+=`, `-=`, `*=`, `/=`, `%=` (associatividade à direita)

### 3.2 Regra do Ponto-e-Vírgula e Retorno Implícito
* Toda instrução dentro de um bloco termina com `;`.
* Se o bloco terminar com uma **expressão sem `;`**, o valor dessa expressão é o valor do bloco (e, se for o corpo de uma função, o valor retornado por ela).
* Se o bloco terminar com `;` (ou for vazio), seu tipo é `void`.
* Funções sem anotação `: Tipo` têm tipo de retorno implícito `void`.

---

## 4. Sistema de Tipos

### 4.1 Tipos Primitivos e Apelidos
| Tipo | Tamanho / Representação | `Copy`? | Observação |
|---|---|---|---|
| `i8`, `i16`, `i32`, `i64` | Inteiro com sinal (1, 2, 4, 8 bytes) | Sim | `int` é apelido exato de `i64` |
| `u8`, `u16`, `u32`, `u64`, `usize` | Inteiro sem sinal (1..8 bytes) | Sim | `usize` tem o tamanho de ponteiro da plataforma |
| `f32`, `f64` | IEEE 754 ponto flutuante (4, 8 bytes) | Sim | `float` é apelido exato de `f64` |
| `bool` | 1 byte (`0` ou `1`) | Sim | Usado em condições de `if` e `while` |
| `char` | 4 bytes (Unicode scalar) | Sim | — |
| `void` | 0 bytes (Zero-Sized Type) | Sim | Representa ausência de valor |
| `string` | `{ ptr: *u8, len: usize, cap: usize }` (heap UTF-8) | **Não (Move)** | Liberada automaticamente via `drop` |

### 4.2 Tipos Compostos e Referências
* **`struct`**: produto de campos nomeados com layout definido.
* **`enum`**: união discriminada (*tagged union*) com tag inteira + payload da maior variante.
* **Referência imutável (`&T`)**: ponteiro não-nulo, válido e somente-leitura para um valor de tipo `T`. `&T` é **`Copy`**.
* **Referência mutável (`&mut T`)**: ponteiro não-nulo, válido e **exclusivo** para um valor de tipo `T`. `&mut T` **não é `Copy`** (sofre *move* ou *reborrow*).

### 4.3 Classificação `Copy` vs `Move` (v0.1)
Na v0.1, um tipo `T` é considerado **`Copy`** automaticamente se:
* For um primitivo escalar (`i*`, `u*`, `usize`, `f*`, `bool`, `char`, `void`), **ou**
* For uma referência imutável `&U`.

Qualquer outro tipo — incluindo `string`, `&mut T`, `struct` e `enum` — segue semântica de **Move** por padrão. *(Nota: na v0.2, `struct`/`enum` compostos apenas de campos `Copy` poderão optar explicitamente por `copy` via atributo ou trait.)*

### 4.4 Inferência Local e Conversões
* Variáveis locais (`const x = ...;` e `let y = ...;`) inferem seu tipo a partir do inicializador e do uso local dentro da função.
* **Assinaturas de funções, campos de `struct` e variantes de `enum` exigem tipos explícitos.**
* **Sem coerções implícitas silenciosas:** somar `i32` com `i64` ou `i64` com `f64` é erro de tipo (`E0201`). Conversões numéricas explícitas serão feitas via `as` (ex.: `x as f64`).
* **Auto-deref em acesso a campos/métodos:** dado `r: &Counter` ou `r: &mut Counter`, `r.value` e `r.get()` desreferenciam automaticamente.

### 4.5 Exaustividade de `match`
* Todo `match` deve cobrir **todas** as variantes possíveis do tipo inspecionado (ou incluir um braço curinga `_ => ...`).
* Todos os braços de um `match` devem produzir o mesmo tipo (exceto braços que divergem via `return`, `break` ou `continue`, que têm tipo `never` / `!`).

---

## 5. Modelo de Memória: Ownership, Drop e Borrow Checker (NLL)

Esta seção define formalmente a semântica verificada pelo **MIR Borrow Checker** antes de qualquer geração de código.

### 5.1 Regras de Ownership
1. **Dono único:** todo valor em execução tem exatamente um dono (uma variável local, campo de struct ou temporário).
2. **Semântica de atribuição e passagem de argumentos (`x = y` ou `f(y)`):**
   * Se `typeof(y)` é `Copy`: o valor é copiado bit a bit; `y` permanece **inicializado** e utilizável.
   * Se `typeof(y)` é `Move`: a posse é transferida; `y` entra no estado **Moved** (não-inicializado). Qualquer leitura ou empréstimo subsequente de `y` é erro (`E0301: use of moved value`).
3. **Reinicialização:** uma variável mutável (`let`) que foi movida pode receber um novo valor (`y = "novo";`), voltando ao estado **Inicializado**.
4. **Partial Moves (campos de `struct`):**
   * Mover um campo `s.name` marca apenas o caminho `s.name` como movido.
   * Outros campos não movidos (`s.age`) ainda podem ser lidos.
   * Usar `s` inteiro ou emprestar `&s` enquanto algum campo estiver movido é erro (`E0301`).
5. **Drop determinístico:**
   * Quando um caminho inicializado sai de escopo (ou é sobrescrito por nova atribuição `y = novo_valor;`), o compilador insere automaticamente `drop(caminho)` na ordem inversa de declaração (**LIFO**).
   * Caminhos no estado **Moved** não recebem `drop` (prevenindo *double free*).
   * Se um valor foi movido apenas em um ramo de um `if`, o MIR gera uma *drop flag* booleana na stack para decidir em runtime se o `drop` deve ocorrer.

### 5.2 Regras de Empréstimo (Borrowing)
Para qualquer caminho de memória `P` (ex.: `x`, `s.campo`, `*r`), em qualquer ponto do programa:
* **Aliasing XOR Mutability:**
  * Podem coexistir **múltiplos empréstimos compartilhados** (`&P`), **OU**
  * Pode existir **exatamente um empréstimo mutável** (`&mut P`).
  * **Nunca ambos ao mesmo tempo.**
* **Requisitos para criar `&mut P`:**
  * A raiz de `P` deve ser mutável (`let`, ou alcançável através de `&mut`). Criar `&mut x` sobre uma variável `const x` é erro (`E0305: cannot borrow immutable variable as mutable`).
* **Restrições enquanto um empréstimo de `P` está ativo:**
  * **Enquanto `&P` (compartilhado) está ativo:**
    * Leitura de `P` e novos `&P` são **permitidos**.
    * Escrita em `P`, `move` de `P` e `&mut P` são **proibidos** (`E0302` / `E0303`).
  * **Enquanto `&mut P` (exclusivo) está ativo:**
    * Qualquer acesso direto a `P` (leitura, escrita, `move`, `&P` ou outro `&mut P`) é **proibido** — todo acesso deve passar pela referência ativa (ou por um *reborrow* dela).
* **Conflitos hierárquicos de caminhos (*Place Disjointness*):**
  * `s.a` e `s.b` são caminhos **disjuntos** — emprestar `&mut s.a` e `&mut s.b` simultaneamente é **válido**!
  * `s` e `s.a` se sobrepõem (prefixo) — emprestar `&mut s` conflita com `&s.a`.
* **Proibição de Dangling References (`E0304`):**
  * Uma referência nunca pode viver mais do que o valor emprestado (ex.: retornar `&local` de uma função ou armazenar `&local` em uma referência de escopo externo é erro).

### 5.3 Non-Lexical Lifetimes (NLL) no MIR
Em vez de estender empréstimos até o `}` do bloco léxico, o Borrow Checker opera sobre o **Grafo de Fluxo de Controle (CFG) do MIR**:

1. **Pontos do CFG:** cada ponto é `(BasicBlock, StatementIndex)`.
2. **Liveness de referências:** uma variável de referência `r` está *viva* em um ponto `p` se existe um caminho no CFG a partir de `p` que lê `r` antes de `r` ser sobrescrita ou sair de escopo.
3. **Região de um empréstimo (*Loan*):** quando ocorre `r = &P` (ou `r = &mut P`) no ponto `p0`, cria-se um empréstimo `L` associado à região de `r`. A região de `L` contém todos os pontos `p` onde `r` (ou qualquer referência derivada de `r`) está **viva**, propagando-se via fluxo de dados (*dataflow fixed-point*) pelas arestas do CFG.
4. **Fim automático no último uso:** assim que o programa passa do último ponto em que `r` é lida, `r` não está mais viva e o empréstimo `L` deixa de estar ativo — liberando `P` imediatamente para mutação, novo borrow ou `move`.
5. **Verificação de conflitos:** em cada instrução do MIR, para cada acesso (leitura, escrita, move, borrow, drop) a um caminho `Q`, o verificador checa todos os empréstimos `L` ativos naquele ponto cujo caminho `P` sobrepõe `Q`, emitindo o diagnóstico exato caso haja incompatibilidade.

### 5.4 Regras de Referências em Funções (Escopo da v0.1)
Para manter a v0.1 completa e sem anotações `'a` explícitas:
* Funções podem receber qualquer número de parâmetros `&T` e `&mut T`.
* **Elisão de retorno por referência (v0.1):**
  * Se uma função retorna `&R` ou `&mut R` e possui **exatamente um** parâmetro de referência (ou `&self` / `&mut self` em um método), a referência retornada herda o tempo de vida desse parâmetro.
  * Retornar referência sem uma fonte única inequívoca (ex.: escolher entre dois parâmetros `x: &T, y: &T`) requer anotações `'a` explícitas — planejadas para a **v0.2** (na v0.1, emite erro informativo `E0306` orientando retornar por valor ou aguardar lifetimes explícitos).
* **`struct`s e `enum`s na v0.1** guardam apenas valores com posse (owned); campos com referências (`&'a T`) entram na **v0.2**.

---

## 6. Diagnósticos de Erro

O compilador agrupa diagnósticos por fase com códigos estáveis e relatórios visuais (via `ariadne`/`miette`):

| Faixa | Fase | Exemplos |
|---|---|---|
| `E0001–E0099` | Léxico | Caractere inválido, string não terminada, comentário de bloco aberto |
| `E0100–E0199` | Sintaxe | Token inesperado, `;` ausente, padrão inválido em `match` |
| `E0200–E0299` | Resolução / Tipos | Símbolo não encontrado, incompatibilidade de tipos (`E0201`), `match` não-exaustivo, retorno incorreto |
| `E0300–E0399` | Ownership / Borrow Checker | `E0301` use-after-move, `E0302` conflito de borrow (`&` vs `&mut`), `E0303` mutação/move de valor emprestado, `E0304` dangling reference, `E0305` `&mut` em variável `const`, `E0306` retorno de referência ambíguo |

### Exemplo de Diagnóstico Esperado (`E0301`)
```text
error[E0301]: use of moved value `name`
  --> examples/errors/use_after_move.ura:8:13
   |
 4 |     const name = "Uranio";
   |           ---- move occurs because `name` has type `string`, which does not implement `Copy`
 5 |     consume(name);
   |             ---- value moved here
...
 8 |     println(name);
   |             ^^^^ value used here after move
   |
   = help: consider borrowing instead: `consume(&name)`
```

### Exemplo de Diagnóstico Esperado (`E0302`)
```text
error[E0302]: cannot borrow `counter` as mutable because it is also borrowed as immutable
  --> examples/errors/borrow_conflict.ura:7:5
   |
 5 |     const r = &counter;
   |               -------- immutable borrow occurs here
 6 |
 7 |     counter.inc(5);
   |     ^^^^^^^^^^^^^^ mutable borrow occurs here
 8 |     println(r.get());
   |             - immutable borrow later used here
```

---

## 7. Funções Built-in Mínimas da v0.1

Para viabilizar programas reais desde o primeiro dia (antes de uma stdlib completa):
* `print(v)` / `println(v)` — aceita primitivos (`i64`, `f64`, `bool`, `char`, `string` e `&string`).
* `assert(cond: bool)` — encerra o programa com erro se `cond == false`.

---

## 8. Exemplo Completo em Uranio (`.ura`)

```rust
// examples/counter.ura
struct Counter {
    value: i64,
}

impl Counter {
    fun new(start: i64): Self {
        Counter { value: start }
    }

    fun inc(&mut self, delta: i64): void {
        self.value += delta;
    }

    fun get(&self): i64 {
        self.value
    }
}

enum Status {
    Ok(i64),
    Overflow,
}

fun classify(c: &Counter): Status {
    if c.get() > 100 {
        Status::Overflow
    } else {
        Status::Ok(c.get())
    }
}

fun main() {
    let counter = Counter::new(10);
    counter.inc(25);

    const r = &counter;
    const status = classify(r); // último uso de `r` — NLL encerra o borrow aqui

    counter.inc(5);             // válido! `r` já não está mais ativo

    match status {
        Status::Ok(v) => println(v),
        Status::Overflow => println(-1),
    };
}
```
