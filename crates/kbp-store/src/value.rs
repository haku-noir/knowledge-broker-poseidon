//! 公開範囲の値と、文字との変換。
//!
//! 値の文字は、ここでだけ解釈する。SQLiteのJSONの関数は、同じ項目が二度あると、ほかの部品と違う
//! 方を読む。

use std::fmt;

use kbp_rules::visibility::{Ai, External, Permit, Provider, Scope};
use serde::de::{Deserialize, Deserializer, Error, MapAccess, Visitor};

/// 外から受け取る値。同じ項目が二度あるもの、知らない項目、`allow` と `deny` のほかの値は断る
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GivenAi(pub Ai);

impl<'de> Deserialize<'de> for GivenAi {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let mut own = from.deserialize_map(Once::<Part>(Vec::new()))?;
        let except = match own.iter().position(|(name, _)| name == "except") {
            Some(at) => own.swap_remove(at).1,
            None => Part::Except(Vec::new()),
        };
        match (own.pop(), own.is_empty(), except) {
            (Some((name, Part::Permit(all))), true, Part::Except(except)) if name == "all" => {
                let except = except.into_iter().map(|(name, own)| {
                    let name = Provider::new(&name).map_err(|_| unreadable())?;
                    Ok((name, own.0))
                });
                Ok(Self(Ai::new(all, except.collect::<Result<Vec<_>, _>>()?)))
            }
            _ => Err(unreadable()),
        }
    }
}

/// 渡された値を、誤りの文に入れない
fn unreadable<E: Error>() -> E {
    E::custom("公開範囲の値の形が違う")
}

/// `all` か `except` の値
enum Part {
    Permit(Permit),
    Except(Vec<(String, OnePermit)>),
}

impl<'de> Deserialize<'de> for Part {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Either;
        impl<'de> Visitor<'de> for Either {
            type Value = Part;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("公開範囲の値")
            }

            fn visit_str<E: Error>(self, text: &str) -> Result<Part, E> {
                Permit::from_name(text)
                    .map(Part::Permit)
                    .ok_or_else(unreadable)
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Part, A::Error> {
                Once(Vec::new()).visit_map(map).map(Part::Except)
            }
        }
        from.deserialize_any(Either)
    }
}

struct OnePermit(Permit);

impl<'de> Deserialize<'de> for OnePermit {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        match Part::deserialize(from)? {
            Part::Permit(own) => Ok(Self(own)),
            Part::Except(_) => Err(unreadable()),
        }
    }
}

/// 同じ名前が二度ない、名前と値の並び
struct Once<T>(Vec<(String, T)>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for Once<T> {
    type Value = Vec<(String, T)>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("公開範囲の値")
    }

    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Self::Value, A::Error> {
        while let Some((name, value)) = map.next_entry::<String, T>()? {
            if self.0.iter().any(|(own, _)| *own == name) {
                return Err(unreadable());
            }
            self.0.push((name, value));
        }
        Ok(self.0)
    }
}

/// 値を、決まった並びの文字にする。同じ値は、必ず同じ文字になる
pub(crate) fn ai_text(ai: &Ai) -> String {
    // どの名前にも、引用符や、加工の要る文字は入らない
    let mut text = format!(r#"{{"all":"{}","except":{{"#, ai.all().name());
    for (at, (name, own)) in ai.except().enumerate() {
        let comma = if at == 0 { "" } else { "," };
        text += comma;
        text += &format!(r#""{}":"{}""#, name.as_str(), own.name());
    }
    text + "}}"
}

/// 保存した値を読む。`ai_text` が書いた形でなければ `None`
pub(crate) fn read_ai(text: &str) -> Option<Ai> {
    let GivenAi(ai) = serde_json::from_str(text).ok()?;
    (ai_text(&ai) == text).then_some(ai)
}

/// `scope_changes` に残す、一組の値
pub(crate) fn scope_text(own: &Scope) -> String {
    let (ai, external) = (ai_text(&own.ai), own.external.name());
    format!(r#"{{"ai":{ai},"external":"{external}"}}"#)
}

/// `scope_text` が書いた、一組の値
pub(crate) fn read_scope(text: &str) -> Option<Scope> {
    let own: serde_json::Value = serde_json::from_str(text).ok()?;
    let own = Scope {
        ai: read_ai(&own["ai"].to_string())?,
        external: External::from_name(own["external"].as_str()?)?,
    };
    (scope_text(&own) == text).then_some(own)
}
