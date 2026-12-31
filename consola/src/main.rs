//! `rustpdf.com`: ejecuta en la consola las órdenes de `rustpdf.exe`.
//!
//! Un programa con ventana no puede escribir en la consola ni hacerla esperar. Este lanzador le pasa las órdenes,
//! muestra lo que responde y termina con su mismo código.

use std::io::{self, Write};
use std::process::{Command, ExitCode, Stdio};
use std::{env, thread};

/// Primer argumento con el que `rustpdf.exe` sabe que debe atender una orden, y no abrir un documento.
const ORDER: &str = "--orden";

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("No se pudo ejecutar rustpdf.exe, que debe estar en la misma carpeta: {e}");
            ExitCode::from(2)
        }
    }
}

fn run() -> io::Result<u8> {
    let program = env::current_exe()?.with_file_name("rustpdf.exe");
    let mut child = Command::new(program)
        .arg(ORDER)
        .args(env::args_os().skip(1))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let errors = child.stderr.take().map(|from| thread::spawn(move || show(from, io::stderr())));
    if let Some(from) = child.stdout.take() {
        show(from, io::stdout());
    }
    if let Some(errors) = errors {
        let _ = errors.join();
    }
    let code = child.wait()?.code().unwrap_or(2);
    Ok(u8::try_from(code).unwrap_or(2))
}

/// Si nadie lee la salida se deja de copiar: al cerrarse el canal, `rustpdf.exe` se detiene.
fn show(mut from: impl io::Read, mut to: impl Write) {
    let _ = io::copy(&mut from, &mut to);
    let _ = to.flush();
}
