// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Patches as TOML: `name` plus parameter keys (SPEC §9.4, REQ PAT-5).
//!
//! ```toml
//! name = "Warm Pad"
//! engine = "sub"
//! "env1.attack" = 0.8
//! ```

use std::path::Path;

use synth_core::params::{self, Curve, ParamDef, Scope};
use synth_core::patch::Patch;

pub fn load(path: &Path) -> Result<Patch, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn parse(text: &str) -> Result<Patch, String> {
    let table: toml::Table = text.parse().map_err(|e| format!("not valid TOML: {e}"))?;
    let mut patch = Patch::new();
    for (key, value) in &table {
        if key == "name" {
            let name = value.as_str().ok_or("`name` must be a string")?;
            if name.len() > 16 || !name.is_ascii() {
                return Err(format!("`name` must be at most 16 ASCII characters: {name:?}"));
            }
            patch.set_name(name);
            continue;
        }
        let def = params::by_key(key).ok_or_else(|| format!("unknown parameter `{key}`"))?;
        if def.scope != Scope::Patch {
            return Err(format!("`{key}` is a {:?} parameter, not a patch parameter", def.scope));
        }
        patch.set(def.id, param_value(def, value)?);
    }
    Ok(patch)
}

/// A TOML value as a parameter's plain value: a number, a boolean (Bool) or a name (Enum); checked against the range.
pub fn param_value(def: &ParamDef, value: &toml::Value) -> Result<f32, String> {
    let key = def.key;
    let v = match (def.curve, value) {
        (Curve::Enum(names), toml::Value::String(s)) => {
            let i = names.iter().position(|n| n == s);
            i.ok_or_else(|| format!("`{key}`: unknown value {s:?} (one of: {})", names.join(", ")))? as f32
        }
        (Curve::Enum(_), _) => return Err(format!("`{key}` takes a name in quotes")),
        (Curve::Bool, toml::Value::Boolean(b)) => f32::from(u8::from(*b)),
        (Curve::Bool, _) => return Err(format!("`{key}` takes true or false")),
        (_, toml::Value::Integer(i)) => *i as f32,
        (_, toml::Value::Float(f)) => *f as f32,
        _ => return Err(format!("`{key}` takes a number")),
    };
    if !(def.min..=def.max).contains(&v) {
        return Err(format!("`{key}` = {v} is outside {} ..= {}", def.min, def.max));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use synth_core::params::ids;

    // REQ: PAT-5
    #[test]
    fn parses_numbers_enums_bools_and_name() {
        let p = parse(
            r#"
            name = "Test"
            engine = "fm"
            "voice.mode" = "legato"
            "env1.attack" = 0.8
            "pitch.bend_range" = 12
            "lfo1.retrigger" = false
            "#,
        )
        .unwrap();
        assert_eq!(p.name(), "Test");
        assert_eq!(p.get(ids::ENGINE), 1.0);
        assert_eq!(p.get(ids::VOICE_MODE), 2.0);
        assert!((p.get(ids::ENV1_ATTACK) - 0.8).abs() < 1e-6);
        assert_eq!(p.get(ids::PITCH_BEND_RANGE), 12.0);
        assert_eq!(p.get(ids::LFO1_RETRIGGER), 0.0);
    }

    // REQ: PAT-4
    #[test]
    fn missing_keys_keep_defaults() {
        assert_eq!(
            parse("name = \"Empty\"").unwrap().get(ids::AMP_LEVEL),
            Patch::new().get(ids::AMP_LEVEL)
        );
        assert_eq!(parse("").unwrap(), Patch::new());
    }

    // REQ: PAT-5
    #[test]
    fn errors_name_the_key() {
        for (text, key) in [
            ("\"no.such\" = 1", "no.such"),
            ("\"env1.attack\" = 99.0", "env1.attack"),
            ("engine = \"organ\"", "engine"),
            ("engine = 1", "engine"),
            ("\"amp.level\" = \"loud\"", "amp.level"),
            ("\"lfo1.retrigger\" = 1", "lfo1.retrigger"),
            ("\"part.volume\" = 0.5", "part.volume"),
        ] {
            let err = parse(text).unwrap_err();
            assert!(err.contains(key), "{text}: {err}");
        }
        assert!(parse("name = \"a name that is far too long\"").is_err());
    }
}
