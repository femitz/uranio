<img src="assets/icon.svg" width="64" height="64" alt="">

# Uranio (`.ura`)

**Uranio** é uma linguagem de programação compilada, estaticamente tipada, com **Ownership + Borrow Checker NLL** (sem Garbage Collector) e **compilação nativa via Cranelift (JIT + AOT)**, implementada do zero em **Rust**.

## Destaques da Arquitetura
* **Parser manual (Recursive Descent + Pratt):** sem geradores de parser, com recuperação de erros e mensagens precisas.
* **Sistema de Tipos + HIR Tipada:** inferência local bidirecional, `struct`, `enum` (ADTs), `impl` com auto-borrow/auto-deref explícitos e verificação de exaustividade de `match`.
* **MIR (Control-Flow Graph) + Borrow Checker NLL:** análise dataflow de *moves* e *partial moves* (`E0301`), conflitos de empréstimo `&T` / `&mut T` (`E0302` / `E0303`), empréstimos disjuntos em campos de struct, detecção de *dangling references* (`E0304`), imutabilidade de `const` (`E0305`) e **Drop Elaboration** com *drop flags* condicionais.
* **Diagnósticos estilo `rustc`:** renderização colorida multi-span com `ariadne` e suporte completo a UTF-8.
* **Backend Nativo Cranelift:** execução imediata via **JIT** (`uranio run`) e geração de executáveis nativos standalone via **AOT** (`uranio build`).

```text
.ura ─▶ Lexer ─▶ Parser (AST) ─▶ Type Checker (HIR) ─▶ MIR (CFG) ─▶ Borrow Checker (NLL) + Drop Elab ─▶ Cranelift (JIT / AOT)
```

## Exemplo (`.ura`)

```rust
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

fun main() {
    let counter = Counter::new(10);
    counter.inc(25);

    const r = &counter;
    println(r.get());   // último uso de `r` — NLL encerra o borrow aqui

    counter.inc(5);     // válido! `r` já não está mais ativo
    println(counter.get());
}
```

## Uso da CLI

```bash
# Executar via Cranelift JIT (código nativo em memória)
cargo run -- run examples/counter.ura
cargo run -- run examples/fibonacci.ura

# Compilar para executável nativo standalone (Cranelift AOT)
cargo run -- build examples/fibonacci.ura -o fib
./fib

# Verificar tipos e Borrow Checker NLL (com diagnósticos ricos)
cargo run -- check examples/counter.ura
cargo run -- check examples/errors/borrow_conflict.ura

# Inspecionar fases intermediárias do compilador
cargo run -- lex examples/counter.ura
cargo run -- dump-ast examples/counter.ura
cargo run -- dump-hir examples/counter.ura
cargo run -- dump-mir examples/counter.ura

# Rodar toda a suíte de testes
cargo test
```

## Documentação
* [Especificação Formal da Linguagem v0.1](docs/spec.md)
* [Arquitetura do Compilador e MIR](docs/architecture.md)
