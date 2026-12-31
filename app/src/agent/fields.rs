//! Os `settings.json` do Claude Code. O app muda neles só um campo por vez, e tudo o que não conhece
//! fica no texto e na ordem em que estava.

use super::config::Paths;
use super::paths::key;
use super::{disk, trust};
use crate::protocol::Scope;
use anyhow::{Context, Result};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use serde_json::value::{RawValue, to_raw_value};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Os arquivos que valem em uma pasta, do que perde ao que ganha. Os da pasta, só se o usuário confia
/// nela.
pub fn files(paths: &Paths, work_dir: &Path) -> Vec<(Scope, PathBuf)> {
    let own = paths.claude.join("settings.json");
    let mut files = vec![(Scope::User, own.clone())];
    if trust::is_trusted(paths, work_dir) {
        let folder = work_dir.join(".claude");
        let project = folder.join("settings.json");
        // Na pasta pessoal, os dois são o mesmo.
        if key(&project) != key(&own) {
            files.push((Scope::Project, project));
        }
        files.push((Scope::Local, folder.join("settings.local.json")));
    }
    files
}

/// Um objeto com os campos na ordem e no texto em que estavam.
#[derive(Default)]
pub struct Fields(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: serde::Deserializer<'de>>(source: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Fields;

            fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
                out.write_str("um objeto")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Fields, A::Error> {
                let mut fields = Vec::new();
                while let Some(field) = map.next_entry()? {
                    fields.push(field);
                }
                Ok(Fields(fields))
            }
        }
        source.deserialize_map(Visitor)
    }
}

fn name_of(file: &Path) -> String {
    let name = file.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

impl Fields {
    /// Um arquivo que não existe é um sem campos.
    pub fn read(file: &Path) -> Result<Self> {
        let name = name_of(file);
        match std::fs::read_to_string(file) {
            Ok(text) if text.trim().is_empty() => Ok(Self::default()),
            // O erro não cita o conteúdo, que pode ter uma chave.
            Ok(text) => serde_json::from_str(text.trim_start_matches('\u{FEFF}'))
                .ok()
                .with_context(|| format!("o {name} do Claude Code não é um arquivo válido")),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("não foi possível ler o {name} do Claude Code")),
        }
    }

    /// Nada, se o campo não existe ou não é do tipo esperado.
    pub fn get<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let field = self.0.iter().rfind(|(field, _)| field == name);
        field.and_then(|(_, value)| serde_json::from_str(value.get()).ok())
    }

    /// Um campo que é um objeto, para mudar só um pedaço dele.
    pub fn inner(&self, name: &str) -> Result<Self> {
        match self.0.iter().rfind(|(field, _)| field == name) {
            Some((_, value)) => serde_json::from_str(value.get())
                .ok()
                .with_context(|| format!("o campo {name} do Claude Code não tem a forma esperada")),
            None => Ok(Self::default()),
        }
    }

    /// `depth` diz quantos objetos há por fora, para o recuo das linhas. Nada retira o campo.
    fn put(&mut self, name: &str, text: Option<String>, depth: usize) -> Result<()> {
        let at = self.0.iter().rposition(|(field, _)| field == name);
        let Some(text) = text else {
            if let Some(at) = at {
                self.0.remove(at);
            }
            return Ok(());
        };
        let text = text.replace('\n', &format!("\n{}", "  ".repeat(depth + 1)));
        let value = RawValue::from_string(text)?;
        match at {
            Some(at) => self.0[at].1 = value,
            None => self.0.push((name.to_owned(), value)),
        }
        Ok(())
    }

    pub fn set(&mut self, name: &str, value: Option<&Value>, depth: usize) -> Result<()> {
        let text = value.map(serde_json::to_string_pretty).transpose()?;
        self.put(name, text, depth)
    }

    /// Um objeto que ficou vazio sai do arquivo.
    pub fn set_inner(&mut self, name: &str, fields: &Self) -> Result<()> {
        // As linhas dele já têm o recuo de onde estavam.
        let text = (!fields.0.is_empty()).then(|| fields.text(1)).transpose()?;
        let at = self.0.iter().rposition(|(field, _)| field == name);
        match (text, at) {
            (Some(text), Some(at)) => self.0[at].1 = RawValue::from_string(text)?,
            (Some(text), None) => self.0.push((name.to_owned(), RawValue::from_string(text)?)),
            (None, Some(at)) => _ = self.0.remove(at),
            (None, None) => {}
        }
        Ok(())
    }

    fn text(&self, depth: usize) -> Result<String> {
        let (outer, inner) = ("  ".repeat(depth), "  ".repeat(depth + 1));
        let line = |(name, value): &(String, Box<RawValue>)| {
            Ok(format!("{inner}{}: {}", to_raw_value(name)?, value.get()))
        };
        let lines = self.0.iter().map(line).collect::<Result<Vec<_>>>()?;
        Ok(format!("{{\n{}\n{outer}}}", lines.join(",\n")))
    }

    pub fn write(&self, file: &Path) -> Result<()> {
        // Um atalho continua sendo um: quem muda é o arquivo a que ele leva.
        let file = &file.canonicalize().unwrap_or_else(|_| file.to_owned());
        disk::replace(file, self.text(0)? + "\n")
            .with_context(|| format!("não foi possível salvar o {} do Claude Code", name_of(file)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unknown_fields_keep_their_text() {
        let folder = std::env::temp_dir().join(format!("sharkagent-campos-{}", std::process::id()));
        let file = folder.join("settings.json");
        std::fs::create_dir_all(&folder).unwrap();
        let before = "{\n  \"novo\": {\"a\":   1.50},\n  \"permissions\": {\n    \"futuro\": [ 1,\n      2 ],\n    \"allow\": [\"A\"]\n  },\n  \"z\": null\n}\n";
        std::fs::write(&file, before).unwrap();
        let mut fields = Fields::read(&file).unwrap();
        let mut inner = fields.inner("permissions").unwrap();
        assert_eq!(inner.get::<Vec<String>>("allow").unwrap(), ["A"]);
        inner.set("allow", Some(&json!(["A"])), 1).unwrap();
        fields.set_inner("permissions", &inner).unwrap();
        fields.write(&file).unwrap();
        let expected = before.replace("[\"A\"]", "[\n      \"A\"\n    ]");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), expected);

        inner.set("allow", None, 1).unwrap();
        inner.set("futuro", None, 1).unwrap();
        fields.set_inner("permissions", &inner).unwrap();
        fields.write(&file).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "{\n  \"novo\": {\"a\":   1.50},\n  \"z\": null\n}\n"
        );
        std::fs::write(&file, r#"{"permissions": 3, "k": "segredo""#).unwrap();
        let refused = format!("{:#}", Fields::read(&file).err().unwrap());
        assert!(refused.contains("não é um arquivo válido") && !refused.contains("segredo"));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
