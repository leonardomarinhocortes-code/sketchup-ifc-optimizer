//! LIMPADOR IFC — um único executável.
//!
//! Arraste um ou mais arquivos .ifc sobre o LimpadorIFC.exe. Ele lê o cabeçalho e
//! escolhe sozinho o que fazer:
//!   * IFC do SketchUp -> remove entourage + funde vértices  -> <nome>_limpo.ifc
//!   * IFC do Revit (ou outro) -> troca palhetas/ripas pesadas por caixas -> <nome>_leve.ifc
//! O original nunca é modificado.
//!
//! Linha de comando:
//!   LimpadorIFC.exe ARQUIVO.ifc [mais.ifc ...]
//!     --preview          só relatório, não grava nada
//!     --guids lista.txt  (SketchUp) remove só os GUIDs listados
//!     --sketchup         força o modo SketchUp
//!     --revit            força o modo Revit
//!     --sem-pausa        não espera ENTER no final

mod revit;
mod sketchup;
mod step;
mod util;

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq)]
enum Modo {
    SketchUp,
    Revit,
}

fn detectar(caminho: &Path) -> Result<(Modo, String), String> {
    let mut f = std::fs::File::open(caminho).map_err(|e| format!("Não consegui abrir: {}", e))?;
    let mut buf = vec![0u8; 64 * 1024];
    let n = f.read(&mut buf).map_err(|e| format!("Não consegui ler: {}", e))?;
    buf.truncate(n);
    let cab = match util::achar(&buf, b"DATA;") {
        Some(p) => &buf[..p],
        None => &buf[..],
    };
    if !util::contem_ci(cab, b"ISO-10303-21") {
        return Err("o arquivo não parece ser um IFC (falta o cabeçalho ISO-10303-21)".into());
    }
    if util::contem_ci(cab, b"SketchUp") {
        return Ok((Modo::SketchUp, "SketchUp".into()));
    }
    if util::contem_ci(cab, b"Revit") {
        return Ok((Modo::Revit, "Revit".into()));
    }
    Ok((Modo::Revit, "desconhecida (usando o modo Revit, que é conservador)".into()))
}

fn pausar(sem_pausa: bool) {
    if sem_pausa || !std::io::stdin().is_terminal() {
        return;
    }
    println!("\nPressione ENTER para fechar...");
    let mut s = String::new();
    let _ = std::io::stdin().read_line(&mut s);
}

fn uso() {
    println!("LIMPADOR IFC v{}", env!("CARGO_PKG_VERSION"));
    println!();
    println!("Como usar: arraste um ou mais arquivos .ifc sobre o LimpadorIFC.exe.");
    println!();
    println!("  IFC do SketchUp -> remove entourage e funde vértices -> <nome>_limpo.ifc");
    println!("  IFC do Revit    -> troca palhetas/ripas pesadas por caixas -> <nome>_leve.ifc");
    println!();
    println!("Pela linha de comando:");
    println!("  LimpadorIFC.exe \"C:\\caminho\\ARQUIVO.ifc\" [opções]");
    println!("    --preview          só mostra o relatório, não grava nada");
    println!("    --guids lista.txt  (SketchUp) remove só os GUIDs listados");
    println!("    --sketchup         força o modo SketchUp");
    println!("    --revit            força o modo Revit");
    println!("    --sem-pausa        não espera ENTER no final");
}

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let mut arquivos: Vec<PathBuf> = Vec::new();
    let mut preview = false;
    let mut sem_pausa = false;
    let mut forcar: Option<Modo> = None;
    let mut guids: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].to_string_lossy().to_lowercase();
        match a.as_str() {
            "--preview" | "--previa" | "--prévia" => preview = true,
            "--sem-pausa" => sem_pausa = true,
            "--sketchup" => forcar = Some(Modo::SketchUp),
            "--revit" => forcar = Some(Modo::Revit),
            "--guids" => {
                i += 1;
                match args.get(i) {
                    Some(g) => guids = Some(PathBuf::from(g)),
                    None => {
                        eprintln!("[ERRO] --guids precisa do caminho de um arquivo .txt");
                        pausar(sem_pausa);
                        std::process::exit(2);
                    }
                }
            }
            "-h" | "--help" | "/?" | "--ajuda" => {
                uso();
                pausar(sem_pausa);
                return;
            }
            _ => arquivos.push(PathBuf::from(&args[i])),
        }
        i += 1;
    }

    if arquivos.is_empty() {
        uso();
        pausar(sem_pausa);
        std::process::exit(1);
    }

    // mensagens de pânico em português (e sem derrubar os outros arquivos)
    std::panic::set_hook(Box::new(|info| {
        eprintln!("\n[ERRO] Falha inesperada no limpador: {}", info);
    }));

    let mut falhas = 0;
    for (k, arq) in arquivos.iter().enumerate() {
        if k > 0 {
            println!("\n");
        }
        let arq = std::path::absolute(arq).unwrap_or(arq.clone());
        let r = std::panic::catch_unwind(|| -> Result<bool, String> {
            if !arq.is_file() {
                return Err(format!("Arquivo não encontrado: {}", arq.display()));
            }
            let ext_ok = arq
                .extension()
                .map(|e| e.eq_ignore_ascii_case("ifc"))
                .unwrap_or(false);
            if !ext_ok {
                return Err(format!("O arquivo não é .ifc: {}", arq.display()));
            }
            let (modo, origem) = match forcar {
                Some(m) => (m, "forçada pela linha de comando".to_string()),
                None => detectar(&arq)?,
            };
            println!("Origem do IFC: {}", origem);
            match modo {
                Modo::SketchUp => sketchup::executar(
                    &arq,
                    &sketchup::Opcoes {
                        preview,
                        guids: guids.as_deref(),
                    },
                ),
                Modo::Revit => {
                    if guids.is_some() {
                        println!("[AVISO] --guids só vale para o modo SketchUp; ignorado.");
                    }
                    revit::executar(&arq, preview)
                }
            }
        });
        match r {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => falhas += 1,
            Ok(Err(e)) => {
                eprintln!("[ERRO] {}", e);
                falhas += 1;
            }
            Err(_) => falhas += 1,
        }
    }
    pausar(sem_pausa);
    if falhas > 0 {
        std::process::exit(1);
    }
}
