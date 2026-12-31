//! Sandboxed WebAssembly host for RGIDE extensions.

use super::manifest::Manifest;
use rgide_ext_api::{API_VERSION, Language, MenuTarget};
use std::path::Path;
use std::sync::Arc;
use wasmi::{Caller, Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder};

/// Bytes of linear memory an extension may use.
pub const MEMORY_LIMIT: usize = 16 * 1024 * 1024;
/// Fuel budget for one activate or command call. A tight loop runs out quickly.
pub const FUEL_LIMIT: u64 = 5_000_000;
/// Largest wasm file the host will load.
pub const WASM_FILE_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandReg {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarReg {
    pub id: String,
    pub label: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuReg {
    pub target: MenuTarget,
    pub id: String,
    pub label: String,
    pub command: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registrations {
    pub commands: Vec<CommandReg>,
    pub toolbar: Vec<ToolbarReg>,
    pub menus: Vec<MenuReg>,
    pub languages: Vec<Language>,
    pub logs: Vec<String>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub document: Option<String>,
    pub registrations: Registrations,
}

struct CallState {
    limits: StoreLimits,
    document: String,
    path: String,
    registrations: Registrations,
    document_written: bool,
}

impl CallState {
    fn new(document: String, path: String) -> Self {
        Self {
            limits: StoreLimitsBuilder::new()
                .memory_size(MEMORY_LIMIT)
                .table_elements(10_000)
                .instances(1)
                .memories(1)
                .tables(4)
                .build(),
            document,
            path,
            registrations: Registrations::default(),
            document_written: false,
        }
    }
}

/// Load and activate an extension. Failures stay in the returned error string.
pub fn activate(dir: &Path, manifest: &Manifest) -> Result<Registrations, String> {
    let wasm = read_wasm(dir, manifest)?;
    let mut state = CallState::new(String::new(), String::new());
    for language in &manifest.language {
        state.registrations.languages.push(language.clone());
    }
    call(&wasm, &mut state, None)?;
    Ok(state.registrations)
}

/// Run one command against a document snapshot.
pub fn run_command(
    dir: &Path,
    manifest: &Manifest,
    command: &str,
    document: &str,
    path: &str,
) -> Result<CommandResult, String> {
    let wasm = read_wasm(dir, manifest)?;
    let mut state = CallState::new(document.to_string(), path.to_string());
    call(&wasm, &mut state, Some(command))?;
    Ok(CommandResult {
        document: state.document_written.then_some(state.document),
        registrations: state.registrations,
    })
}

fn read_wasm(dir: &Path, manifest: &Manifest) -> Result<Vec<u8>, String> {
    let path = manifest.wasm_path(dir);
    let meta = std::fs::metadata(&path)
        .map_err(|err| format!("Could not read {}: {err}", path.display()))?;
    if meta.len() > WASM_FILE_LIMIT {
        return Err(format!(
            "{} is larger than the {} byte extension limit",
            path.display(),
            WASM_FILE_LIMIT
        ));
    }
    std::fs::read(&path).map_err(|err| format!("Could not read {}: {err}", path.display()))
}

fn call(wasm: &[u8], state: &mut CallState, command: Option<&str>) -> Result<(), String> {
    let mut config = Config::default();
    config.consume_fuel(true);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, wasm).map_err(|err| format!("Invalid wasm: {err}"))?;
    let mut store = Store::new(
        &engine,
        std::mem::replace(state, CallState::new(String::new(), String::new())),
    );
    store.limiter(|state| &mut state.limits);
    store
        .set_fuel(FUEL_LIMIT)
        .map_err(|err| format!("Could not set the extension time limit: {err}"))?;

    let mut linker = Linker::new(&engine);
    link_host(&mut linker).map_err(|err| format!("Could not bind the extension host: {err}"))?;
    let instance = linker
        .instantiate_and_start(&mut store, &module)
        .map_err(|err| trap_message("load", err))?;

    let version = instance
        .get_typed_func::<(), i32>(&store, "rgide_api_version")
        .map_err(|_| "Extension does not export rgide_api_version".to_string())?;
    let version = version
        .call(&mut store, ())
        .map_err(|err| trap_message("rgide_api_version", err))?;
    if version != API_VERSION as i32 {
        *state = store.into_data();
        return Err(format!(
            "Extension API {version} is not supported; this editor supports {API_VERSION}"
        ));
    }

    let activate = instance
        .get_typed_func::<(), i32>(&store, "rgide_activate")
        .map_err(|_| "Extension does not export rgide_activate".to_string())?;
    activate
        .call(&mut store, ())
        .map_err(|err| trap_message("activate", err))?;

    if let Some(command) = command {
        let alloc = instance
            .get_typed_func::<i32, i32>(&store, "rgide_alloc")
            .map_err(|_| "Extension does not export rgide_alloc".to_string())?;
        let bytes = command.as_bytes();
        let ptr = alloc
            .call(&mut store, bytes.len() as i32)
            .map_err(|err| trap_message("rgide_alloc", err))?;
        write_guest(&mut store, &instance, ptr, bytes)?;
        let run = instance
            .get_typed_func::<(i32, i32), i32>(&store, "rgide_run_command")
            .map_err(|_| "Extension does not export rgide_run_command".to_string())?;
        run.call(&mut store, (ptr, bytes.len() as i32))
            .map_err(|err| trap_message("command", err))?;
    }

    *state = store.into_data();
    Ok(())
}

fn trap_message(stage: &str, err: wasmi::Error) -> String {
    let text = err.to_string();
    if text.contains("fuel") {
        format!("Extension stopped during {stage}: it ran longer than the time limit")
    } else {
        format!("Extension stopped during {stage}: {text}")
    }
}

fn write_guest(
    store: &mut Store<CallState>,
    instance: &wasmi::Instance,
    ptr: i32,
    bytes: &[u8],
) -> Result<(), String> {
    let memory = instance
        .get_memory(&store, "memory")
        .ok_or_else(|| "Extension does not export memory".to_string())?;
    memory
        .write(store, ptr as usize, bytes)
        .map_err(|err| format!("Could not write into extension memory: {err}"))
}

fn link_host(linker: &mut Linker<CallState>) -> Result<(), wasmi::Error> {
    linker.func_wrap(
        "rgide",
        "host_log",
        |mut caller: Caller<'_, CallState>, ptr: i32, len: i32| {
            if let Some(text) = read_guest(&mut caller, ptr, len) {
                caller.data_mut().registrations.logs.push(text);
            }
        },
    )?;
    linker.func_wrap(
        "rgide",
        "host_set_status",
        |mut caller: Caller<'_, CallState>, ptr: i32, len: i32| {
            if let Some(text) = read_guest(&mut caller, ptr, len) {
                caller.data_mut().registrations.status = Some(text);
            }
        },
    )?;
    linker.func_wrap(
        "rgide",
        "host_register_command",
        |mut caller: Caller<'_, CallState>,
         id_ptr: i32,
         id_len: i32,
         title_ptr: i32,
         title_len: i32| {
            let id = read_guest(&mut caller, id_ptr, id_len).unwrap_or_default();
            let title = read_guest(&mut caller, title_ptr, title_len).unwrap_or_default();
            if !id.is_empty() {
                caller
                    .data_mut()
                    .registrations
                    .commands
                    .push(CommandReg { id, title });
            }
        },
    )?;
    linker.func_wrap(
        "rgide",
        "host_register_toolbar",
        |mut caller: Caller<'_, CallState>,
         id_ptr: i32,
         id_len: i32,
         label_ptr: i32,
         label_len: i32,
         command_ptr: i32,
         command_len: i32| {
            let id = read_guest(&mut caller, id_ptr, id_len).unwrap_or_default();
            let label = read_guest(&mut caller, label_ptr, label_len).unwrap_or_default();
            let command = read_guest(&mut caller, command_ptr, command_len).unwrap_or_default();
            if !id.is_empty() && !command.is_empty() {
                caller
                    .data_mut()
                    .registrations
                    .toolbar
                    .push(ToolbarReg { id, label, command });
            }
        },
    )?;
    linker.func_wrap(
        "rgide",
        "host_register_menu",
        |mut caller: Caller<'_, CallState>,
         target_ptr: i32,
         target_len: i32,
         id_ptr: i32,
         id_len: i32,
         label_ptr: i32,
         label_len: i32,
         command_ptr: i32,
         command_len: i32| {
            let target = read_guest(&mut caller, target_ptr, target_len).unwrap_or_default();
            let id = read_guest(&mut caller, id_ptr, id_len).unwrap_or_default();
            let label = read_guest(&mut caller, label_ptr, label_len).unwrap_or_default();
            let command = read_guest(&mut caller, command_ptr, command_len).unwrap_or_default();
            if let Some(target) = MenuTarget::parse(&target)
                && !id.is_empty()
                && !command.is_empty()
            {
                caller.data_mut().registrations.menus.push(MenuReg {
                    target,
                    id,
                    label,
                    command,
                });
            }
        },
    )?;
    linker.func_wrap(
        "rgide",
        "host_register_language",
        |mut caller: Caller<'_, CallState>, ptr: i32, len: i32| {
            let Some(json) = read_guest(&mut caller, ptr, len) else {
                return;
            };
            if let Ok(language) = serde_json::from_str::<Language>(&json)
                && !language.id.is_empty()
            {
                caller.data_mut().registrations.languages.push(language);
            }
        },
    )?;
    linker.func_wrap(
        "rgide",
        "host_document_len",
        |caller: Caller<'_, CallState>| caller.data().document.len() as i32,
    )?;
    linker.func_wrap(
        "rgide",
        "host_document_read",
        |mut caller: Caller<'_, CallState>, ptr: i32, cap: i32| -> i32 {
            let bytes = caller.data().document.as_bytes().to_vec();
            let n = bytes.len().min(cap.max(0) as usize);
            if write_caller(&mut caller, ptr, &bytes[..n]).is_err() {
                return -1;
            }
            n as i32
        },
    )?;
    linker.func_wrap(
        "rgide",
        "host_document_write",
        |mut caller: Caller<'_, CallState>, ptr: i32, len: i32| -> i32 {
            let Some(text) = read_guest(&mut caller, ptr, len) else {
                return 0;
            };
            let state = caller.data_mut();
            state.document = text;
            state.document_written = true;
            1
        },
    )?;
    linker.func_wrap(
        "rgide",
        "host_document_path",
        |mut caller: Caller<'_, CallState>, ptr: i32, cap: i32| -> i32 {
            let bytes = caller.data().path.as_bytes().to_vec();
            let n = bytes.len().min(cap.max(0) as usize);
            if write_caller(&mut caller, ptr, &bytes[..n]).is_err() {
                return -1;
            }
            n as i32
        },
    )?;
    Ok(())
}

fn read_guest(caller: &mut Caller<'_, CallState>, ptr: i32, len: i32) -> Option<String> {
    if ptr < 0 || len < 0 || len > 1_000_000 {
        return None;
    }
    let memory = caller.get_export("memory")?.into_memory()?;
    let mut buf = vec![0u8; len as usize];
    memory.read(&caller, ptr as usize, &mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn write_caller(caller: &mut Caller<'_, CallState>, ptr: i32, bytes: &[u8]) -> Result<(), ()> {
    if ptr < 0 {
        return Err(());
    }
    let memory = caller
        .get_export("memory")
        .and_then(|ext| ext.into_memory())
        .ok_or(())?;
    memory.write(caller, ptr as usize, bytes).map_err(|_| ())
}

/// Shared wasm bytes, kept so the UI can reload without rereading immediately.
pub type WasmBytes = Arc<[u8]>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::manifest::Manifest;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rgide-ext-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_ext(dir: &Path, wat: &str) -> Manifest {
        let wasm = wat::parse_str(wat).expect("wat");
        fs::write(dir.join("ext.wasm"), wasm).unwrap();
        fs::write(
            dir.join("rgide-extension.toml"),
            "id = \"test.ext\"\nname = \"Test\"\nversion = \"0.1.0\"\napi = 1\nwasm = \"ext.wasm\"\n",
        )
        .unwrap();
        Manifest::load(dir).unwrap()
    }

    #[test]
    fn sample_extension_registers_and_edits_the_document() {
        let dir = Path::new("extensions/sample-hello");
        let manifest = Manifest::load(dir).expect("sample manifest");
        let registrations = activate(dir, &manifest).expect("sample activate");
        assert!(
            registrations
                .commands
                .iter()
                .any(|command| command.id == "sample.hello.insert"),
            "{registrations:?}"
        );
        assert!(
            registrations
                .toolbar
                .iter()
                .any(|button| button.label == "Hello")
        );
        assert!(
            registrations
                .menus
                .iter()
                .any(|item| item.label == "Insert greeting")
        );
        assert!(
            registrations
                .languages
                .iter()
                .any(|language| language.id == "notes")
        );
        let result = run_command(
            dir,
            &manifest,
            "sample.hello.insert",
            "todo buy milk\n",
            "inbox.note",
        )
        .expect("sample command");
        let text = result.document.expect("document edit");
        assert!(text.contains("# hello from the sample extension"), "{text}");
    }

    #[test]
    fn hanging_activate_hits_the_time_limit() {
        let dir = temp_dir("hang");
        let manifest = write_ext(
            &dir,
            r#"(module
                (func (export "rgide_api_version") (result i32) i32.const 1)
                (func (export "rgide_activate") (result i32)
                  (loop $spin (br $spin))
                  i32.const 0)
            )"#,
        );
        let err = activate(&dir, &manifest).unwrap_err();
        assert!(err.contains("time limit"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn trapping_activate_does_not_panic() {
        let dir = temp_dir("trap");
        let manifest = write_ext(
            &dir,
            r#"(module
                (func (export "rgide_api_version") (result i32) i32.const 1)
                (func (export "rgide_activate") (result i32) unreachable)
            )"#,
        );
        let err = activate(&dir, &manifest).unwrap_err();
        assert!(err.contains("activate"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn memory_growth_past_the_limit_fails_the_call() {
        let dir = temp_dir("mem");
        let manifest = write_ext(
            &dir,
            r#"(module
                (memory (export "memory") 1)
                (func (export "rgide_api_version") (result i32) i32.const 1)
                (func (export "rgide_activate") (result i32)
                  (drop (memory.grow (i32.const 400)))
                  i32.const 0)
            )"#,
        );
        // 400 pages is about 25 MiB, past the 16 MiB cap. The grow returns -1
        // and activate still finishes; a module that starts over the cap fails to load.
        activate(&dir, &manifest).expect("grow past the limit is refused, not fatal");
        let manifest = write_ext(
            &dir,
            r#"(module
                (memory (export "memory") 400)
                (func (export "rgide_api_version") (result i32) i32.const 1)
                (func (export "rgide_activate") (result i32) i32.const 0)
            )"#,
        );
        let err = activate(&dir, &manifest).unwrap_err();
        assert!(!err.is_empty(), "{err}");
        let _ = fs::remove_dir_all(dir);
    }
}
