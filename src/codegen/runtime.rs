use std::alloc::{Layout, alloc, dealloc};
use std::io::{self, Write};
use std::slice;
use std::sync::{Mutex, OnceLock};

use cranelift_jit::JITBuilder;

/// Representação em memória (C ABI) do tipo `string` do Uranio (24 bytes, align 8).
#[repr(C)]
pub struct UranioString {
    pub ptr: *mut u8,
    pub len: u64,
    pub cap: u64,
}

// Captura opcional de stdout para testes determinísticos em JIT (sem interferir no CLI normal).
static CAPTURE_BUFFER: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn capture_cell() -> &'static Mutex<Option<String>> {
    CAPTURE_BUFFER.get_or_init(|| Mutex::new(None))
}

/// Inicia captura de stdout das funções de runtime (usado em testes automatizados).
pub fn begin_output_capture() {
    let mut guard = capture_cell().lock().unwrap();
    *guard = Some(String::new());
}

/// Encerra captura e retorna tudo que o programa Uranio imprimiu.
pub fn end_output_capture() -> String {
    let mut guard = capture_cell().lock().unwrap();
    guard.take().unwrap_or_default()
}

fn emit_output(text: &str) {
    let mut guard = capture_cell().lock().unwrap();
    if let Some(buf) = guard.as_mut() {
        buf.push_str(text);
    } else {
        let mut stdout = io::stdout();
        let _ = stdout.write_all(text.as_bytes());
        let _ = stdout.flush();
    }
}

/// Registra todos os símbolos de runtime no `JITBuilder`.
pub fn register_jit_symbols(builder: &mut JITBuilder) {
    builder.symbol("uranio_print_i64", uranio_print_i64 as *const u8);
    builder.symbol("uranio_println_i64", uranio_println_i64 as *const u8);
    builder.symbol("uranio_print_u64", uranio_print_u64 as *const u8);
    builder.symbol("uranio_println_u64", uranio_println_u64 as *const u8);
    builder.symbol("uranio_print_f64", uranio_print_f64 as *const u8);
    builder.symbol("uranio_println_f64", uranio_println_f64 as *const u8);
    builder.symbol("uranio_print_bool", uranio_print_bool as *const u8);
    builder.symbol("uranio_println_bool", uranio_println_bool as *const u8);
    builder.symbol("uranio_print_char", uranio_print_char as *const u8);
    builder.symbol("uranio_println_char", uranio_println_char as *const u8);
    builder.symbol("uranio_print_str", uranio_print_str as *const u8);
    builder.symbol("uranio_println_str", uranio_println_str as *const u8);
    builder.symbol("uranio_str_from_lit", uranio_str_from_lit as *const u8);
    builder.symbol("uranio_str_drop", uranio_str_drop as *const u8);
    builder.symbol("uranio_assert", uranio_assert as *const u8);
}

pub extern "C" fn uranio_print_i64(v: i64) {
    emit_output(&format!("{v}"));
}

pub extern "C" fn uranio_println_i64(v: i64) {
    emit_output(&format!("{v}\n"));
}

pub extern "C" fn uranio_print_u64(v: u64) {
    emit_output(&format!("{v}"));
}

pub extern "C" fn uranio_println_u64(v: u64) {
    emit_output(&format!("{v}\n"));
}

pub extern "C" fn uranio_print_f64(v: f64) {
    emit_output(&format!("{v}"));
}

pub extern "C" fn uranio_println_f64(v: f64) {
    emit_output(&format!("{v}\n"));
}

pub extern "C" fn uranio_print_bool(v: u8) {
    emit_output(if v != 0 { "true" } else { "false" });
}

pub extern "C" fn uranio_println_bool(v: u8) {
    emit_output(if v != 0 { "true\n" } else { "false\n" });
}

pub extern "C" fn uranio_print_char(v: u32) {
    if let Some(c) = char::from_u32(v) {
        emit_output(&format!("{c}"));
    }
}

pub extern "C" fn uranio_println_char(v: u32) {
    if let Some(c) = char::from_u32(v) {
        emit_output(&format!("{c}\n"));
    }
}

/// # Safety
/// `s` deve apontar para um `UranioString` válido.
pub unsafe extern "C" fn uranio_print_str(s: *const UranioString) {
    if s.is_null() {
        return;
    }
    let str_ref = unsafe { &*s };
    if str_ref.ptr.is_null() || str_ref.len == 0 {
        return;
    }
    let bytes = unsafe { slice::from_raw_parts(str_ref.ptr, str_ref.len as usize) };
    let text = String::from_utf8_lossy(bytes);
    emit_output(&text);
}

/// # Safety
/// `s` deve apontar para um `UranioString` válido.
pub unsafe extern "C" fn uranio_println_str(s: *const UranioString) {
    unsafe { uranio_print_str(s) };
    emit_output("\n");
}

/// # Safety
/// `out` deve apontar para espaço válido para `UranioString` e `data[..len]` deve ser legível.
pub unsafe extern "C" fn uranio_str_from_lit(
    out: *mut UranioString,
    data: *const u8,
    len: u64,
) {
    if out.is_null() {
        return;
    }
    if len == 0 || data.is_null() {
        unsafe {
            (*out).ptr = std::ptr::null_mut();
            (*out).len = 0;
            (*out).cap = 0;
        }
        return;
    }
    let size = len as usize;
    let layout = Layout::from_size_align(size, 1).expect("valid string layout");
    let buf = unsafe { alloc(layout) };
    if buf.is_null() {
        std::alloc::handle_alloc_error(layout);
    }
    unsafe {
        std::ptr::copy_nonoverlapping(data, buf, size);
        (*out).ptr = buf;
        (*out).len = len;
        (*out).cap = len;
    }
}

/// # Safety
/// `s` deve apontar para um `UranioString` inicializado por `uranio_str_from_lit`.
pub unsafe extern "C" fn uranio_str_drop(s: *mut UranioString) {
    if s.is_null() {
        return;
    }
    let str_ref = unsafe { &mut *s };
    if !str_ref.ptr.is_null() && str_ref.cap > 0 {
        let layout = Layout::from_size_align(str_ref.cap as usize, 1).expect("valid layout");
        unsafe { dealloc(str_ref.ptr, layout) };
    }
    str_ref.ptr = std::ptr::null_mut();
    str_ref.len = 0;
    str_ref.cap = 0;
}

pub extern "C" fn uranio_assert(cond: u8) {
    if cond == 0 {
        eprintln!("uranio runtime error: assertion failed");
        std::process::exit(101);
    }
}

/// Código C99 mínimo linkado automaticamente em binários AOT (`uranio build`).
/// Mantém exatamente a mesma ABI das funções JIT acima, gerando executáveis standalone minúsculos.
pub const AOT_RUNTIME_C: &str = r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    uint8_t *ptr;
    uint64_t len;
    uint64_t cap;
} UranioString;

void uranio_print_i64(int64_t v) { printf("%lld", (long long)v); }
void uranio_println_i64(int64_t v) { printf("%lld\n", (long long)v); }
void uranio_print_u64(uint64_t v) { printf("%llu", (unsigned long long)v); }
void uranio_println_u64(uint64_t v) { printf("%llu\n", (unsigned long long)v); }
void uranio_print_f64(double v) { printf("%g", v); }
void uranio_println_f64(double v) { printf("%g\n", v); }
void uranio_print_bool(uint8_t v) { fputs(v ? "true" : "false", stdout); }
void uranio_println_bool(uint8_t v) { fputs(v ? "true\n" : "false\n", stdout); }
void uranio_print_char(uint32_t v) { putchar((int)v); }
void uranio_println_char(uint32_t v) { putchar((int)v); putchar('\n'); }

void uranio_print_str(const UranioString *s) {
    if (s && s->ptr && s->len > 0) {
        fwrite(s->ptr, 1, (size_t)s->len, stdout);
    }
}

void uranio_println_str(const UranioString *s) {
    uranio_print_str(s);
    putchar('\n');
}

void uranio_str_from_lit(UranioString *out, const uint8_t *data, uint64_t len) {
    if (!out) return;
    if (len == 0 || !data) {
        out->ptr = NULL;
        out->len = 0;
        out->cap = 0;
        return;
    }
    uint8_t *buf = (uint8_t *)malloc((size_t)len);
    if (!buf) {
        fprintf(stderr, "uranio runtime error: out of memory\n");
        exit(1);
    }
    memcpy(buf, data, (size_t)len);
    out->ptr = buf;
    out->len = len;
    out->cap = len;
}

void uranio_str_drop(UranioString *s) {
    if (!s) return;
    if (s->ptr && s->cap > 0) {
        free(s->ptr);
    }
    s->ptr = NULL;
    s->len = 0;
    s->cap = 0;
}

void uranio_assert(uint8_t cond) {
    if (!cond) {
        fprintf(stderr, "uranio runtime error: assertion failed\n");
        exit(101);
    }
}

extern void uranio_main(void);

int main(void) {
    uranio_main();
    return 0;
}
"#;
