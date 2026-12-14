pub mod compiler;
pub mod layout;
pub mod runtime;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use cranelift_codegen::settings::{self, Configurable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_object::{ObjectBuilder, ObjectModule};

use crate::mir::MirProgram;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Compila o `MirProgram` para código de máquina nativo em memória via Cranelift JIT
/// e executa `fun main()`.
pub fn run_jit(mir: &MirProgram) -> Result<(), String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| format!("cranelift flag error: {e}"))?;

    let isa_builder = cranelift_native::builder()
        .map_err(|e| format!("host architecture not supported by Cranelift: {e}"))?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| format!("cranelift ISA error: {e}"))?;

    let mut jit_builder = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
    runtime::register_jit_symbols(&mut jit_builder);

    let mut module = JITModule::new(jit_builder);
    let main_id = compiler::compile_mir_module(&mut module, mir)?
        .ok_or_else(|| "no `fun main()` found in program".to_string())?;

    module
        .finalize_definitions()
        .map_err(|e| format!("cranelift JIT finalize error: {e}"))?;

    let code_ptr = module.get_finalized_function(main_id);
    // SAFETY: `uranio_main` foi compilada com assinatura `extern "C" fn()` e finalizada pelo JIT.
    let main_fn: extern "C" fn() = unsafe { std::mem::transmute(code_ptr) };
    main_fn();

    Ok(())
}

/// Compila o `MirProgram` para código de máquina nativo (objeto `.o` via Cranelift AOT)
/// e linka com o runtime mínimo C99 produzindo um executável standalone em `output_path`.
pub fn build_executable(mir: &MirProgram, output_path: &Path) -> Result<(), String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| format!("cranelift flag error: {e}"))?;
    flag_builder
        .set("is_pic", "true")
        .map_err(|e| format!("cranelift PIC flag error: {e}"))?;

    let isa_builder = cranelift_native::builder()
        .map_err(|e| format!("host architecture not supported by Cranelift: {e}"))?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| format!("cranelift ISA error: {e}"))?;

    let obj_builder = ObjectBuilder::new(
        isa,
        "uranio_program",
        cranelift_module::default_libcall_names(),
    )
    .map_err(|e| format!("cranelift ObjectBuilder error: {e}"))?;

    let mut module = ObjectModule::new(obj_builder);
    let has_main = compiler::compile_mir_module(&mut module, mir)?.is_some();
    if !has_main {
        return Err("no `fun main()` found in program".to_string());
    }

    let product = module.finish();
    let obj_bytes = product
        .emit()
        .map_err(|e| format!("failed to emit native object file: {e}"))?;

    let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let temp_dir = std::env::temp_dir();
    let obj_path = temp_dir.join(format!("uranio_{pid}_{id}.o"));
    let rt_path = temp_dir.join(format!("uranio_rt_{pid}_{id}.c"));

    fs::write(&obj_path, &obj_bytes)
        .map_err(|e| format!("failed to write temporary object file: {e}"))?;
    fs::write(&rt_path, runtime::AOT_RUNTIME_C)
        .map_err(|e| format!("failed to write temporary runtime C file: {e}"))?;

    let status = Command::new("cc")
        .arg("-O2")
        .arg(&obj_path)
        .arg(&rt_path)
        .arg("-o")
        .arg(output_path)
        .output();

    let _ = fs::remove_file(&obj_path);
    let _ = fs::remove_file(&rt_path);

    let output = status.map_err(|e| format!("failed to invoke system linker `cc`: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("linker `cc` failed:\n{stderr}"));
    }

    Ok(())
}
