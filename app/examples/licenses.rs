//! Reúne as licenças do que vai no pacote: `cargo run --example licenses -- SAIDA.txt`.

use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

const LINE: &str = "================================================================================";

/// O que vai no pacote sem ser um crate.
const OTHERS: &str = "\
ONNX Runtime, Copyright (c) Microsoft Corporation, licença MIT
  https://github.com/microsoft/onnxruntime/blob/main/LICENSE
DirectML.dll, Microsoft Corporation, termos do pacote Microsoft.AI.DirectML
  https://www.nuget.org/packages/Microsoft.AI.DirectML
Windows App Runtime e WinUI 3, Microsoft Corporation, termos do Windows App SDK
  https://www.nuget.org/packages/Microsoft.WindowsAppSDK.Runtime
Microsoft.Web.WebView2.Core.dll, Microsoft Corporation, termos do pacote Microsoft.Web.WebView2
  https://www.nuget.org/packages/Microsoft.Web.WebView2
Bibliotecas do Visual C++, Microsoft Corporation, termos de redistribuição do Visual Studio
  https://learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files

Os modelos de voz e de ditado não vão no pacote; o instalador os baixa do Hugging Face, se pedido:
Chatterbox multilíngue v3, Resemble AI, licença MIT
  https://huggingface.co/ResembleAI/chatterbox
Parakeet TDT 0.6B v3, NVIDIA, licença CC BY 4.0, convertido para ONNX e 8 bits por istupakov
  https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3
";

fn main() {
    let output = std::env::args().nth(1).expect("informe o arquivo de saída");
    let data = run(
        "cargo",
        &[
            "metadata",
            "--format-version=1",
            "--locked",
            "--filter-platform=x86_64-pc-windows-msvc",
        ],
    );
    let data: Value = serde_json::from_str(&data).expect("cargo metadata");
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut without = Vec::new();
    for package in shipped(&data) {
        let name = format!("{} {}", text(&package["name"]), text(&package["version"]));
        let folder = Path::new(text(&package["manifest_path"])).parent().unwrap();
        let files = licenses(folder);
        if files.is_empty() {
            let authors = package["authors"].as_array().into_iter().flatten().map(text);
            let authors = authors.collect::<Vec<_>>().join(", ");
            let (license, address) = (text(&package["license"]), text(&package["repository"]));
            assert!(!license.is_empty(), "{name} não diz a licença");
            without.push(format!("{name}, {authors}, licença {license}\n  {address}"));
        }
        for file in files {
            texts.entry(read(&file)).or_default().push(name.clone());
        }
    }
    let rust = run("rustc", &["--print", "sysroot"]);
    let standard = standard_library(&Path::new(rust.trim()).join("share/doc"));
    let names = texts
        .entry(read(&standard.expect("licença do Rust")))
        .or_default();
    names.push("Biblioteca padrão do Rust".into());

    let mut result =
        format!("O SharkAgent inclui os componentes abaixo, cada um sob a sua licença.\n\n{OTHERS}");
    for name in ["mermaid", "katex"] {
        let file = PathBuf::from(format!("assets/viewer/{name}-LICENSE.txt"));
        texts.entry(read(&file)).or_default().push(name.to_owned());
    }
    if !without.is_empty() {
        let list = without.join("\n");
        result += &format!("\nCrates que não trazem o texto da licença:\n{list}\n");
    }
    for (text, names) in texts {
        result += &format!("\n{LINE}\n{}\n{LINE}\n\n{text}\n", names.join(", "));
    }
    std::fs::write(output, result.replace('\n', "\r\n")).expect("gravar as licenças");
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn run(program: &str, arguments: &[&str]) -> String {
    let output = Command::new(program).args(arguments).output().expect(program);
    assert!(output.status.success(), "{program} falhou");
    String::from_utf8(output.stdout).expect("saída em UTF-8")
}

fn read(file: &Path) -> String {
    let text = std::fs::read(file).expect("ler a licença");
    String::from_utf8_lossy(&text)
        .replace("\r\n", "\n")
        .trim()
        .to_owned()
}

/// Dependências normais, sem as que só rodam durante a compilação.
fn shipped(data: &Value) -> Vec<&Value> {
    let index = |list: &Value| -> HashMap<String, usize> {
        let items = list.as_array().unwrap().iter().enumerate();
        items
            .map(|(at, item)| (text(&item["id"]).to_owned(), at))
            .collect()
    };
    let (packages, nodes) = (&data["packages"], &data["resolve"]["nodes"]);
    let (package_at, node_at) = (index(packages), index(nodes));
    let root = text(&data["resolve"]["root"]);
    let (mut seen, mut queue) = (HashSet::new(), vec![root]);
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        for dependency in nodes[node_at[id]]["deps"].as_array().unwrap() {
            let id = text(&dependency["pkg"]);
            let mut kinds = dependency["dep_kinds"].as_array().unwrap().iter();
            let mut targets = packages[package_at[id]]["targets"].as_array().unwrap().iter();
            let macros = targets.any(|target| target["kind"][0] == "proc-macro");
            if kinds.any(|kind| kind["kind"].is_null()) && !macros {
                queue.push(id);
            }
        }
    }
    seen.remove(root);
    let mut shipped: Vec<_> = seen.into_iter().map(|id| &packages[package_at[id]]).collect();
    shipped.sort_by_key(|package| text(&package["name"]));
    shipped
}

/// O lugar muda com a versão do Rust.
fn standard_library(folder: &Path) -> Option<PathBuf> {
    let files = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path());
    let (folders, files): (Vec<_>, Vec<_>) = files.partition(|path| path.is_dir());
    let is_mit = |file: &PathBuf| {
        file.file_name()
            .is_some_and(|name| name == "LICENSE-MIT" || name == "LICENSE-MIT.txt")
    };
    let here = files.into_iter().find(is_mit);
    here.or_else(|| folders.iter().find_map(|folder| standard_library(folder)))
}

/// A licença MIT, se houver; senão, todas as que o crate traz.
fn licenses(folder: &Path) -> Vec<PathBuf> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let name = |file: &Path| file.file_name().unwrap().to_string_lossy().to_lowercase();
    let mut files: Vec<_> = files
        .map(|entry| entry.path())
        .filter(|file| file.is_file())
        .filter(|file| {
            ["licen", "copying", "unlicense"]
                .iter()
                .any(|start| name(file).starts_with(start))
        })
        .collect();
    files.sort();
    let mit = files.iter().find(|file| name(file).contains("mit"));
    mit.cloned().map_or(files, |file| vec![file])
}
