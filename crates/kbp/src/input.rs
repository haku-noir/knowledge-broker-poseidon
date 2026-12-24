//! 入力のJSON。知らない項目、二度ある項目、形の違う値を断る。

use std::fmt;

use kbp_rules::actors::Claim;
use kbp_rules::ids::Ulid;
use kbp_rules::reason::Reason;
use kbp_rules::refs::Ref;
use kbp_rules::visibility::Ai;
use kbp_store::GivenAi;
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value, json};

use crate::args::DECIDED_BY;
use crate::refusal::Refusal;

/// 同じ鍵が二度あるオブジェクトを断って読んだ値
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_any(StrictVisitor).map(Self)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSONの値")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, own: bool) -> Result<Value, E> {
        Ok(own.into())
    }

    fn visit_i64<E>(self, own: i64) -> Result<Value, E> {
        Ok(own.into())
    }

    fn visit_u64<E>(self, own: u64) -> Result<Value, E> {
        Ok(own.into())
    }

    fn visit_f64<E>(self, own: f64) -> Result<Value, E> {
        Ok(own.into())
    }

    fn visit_str<E>(self, own: &str) -> Result<Value, E> {
        Ok(own.into())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut from: A) -> Result<Value, A::Error> {
        let mut all = Vec::new();
        while let Some(Strict(own)) = from.next_element()? {
            all.push(own);
        }
        Ok(all.into())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut from: A) -> Result<Value, A::Error> {
        let mut all = Map::new();
        while let Some((key, Strict(own))) = from.next_entry()? {
            if all.insert(key, own).is_some() {
                return Err(A::Error::custom("同じ鍵が二度ある"));
            }
        }
        Ok(all.into())
    }
}

/// 同じ鍵が二度なく、JSONとして読める値
pub fn json(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok().map(|Strict(own)| own)
}

/// AIに送ってよいかの値
pub fn ai(own: &Value) -> Option<Ai> {
    GivenAi::deserialize(own).ok().map(|own| own.0)
}

/// `allow,codex=deny` の形で渡された値を、`--input` と同じ形にする
pub fn ai_argument(text: &str) -> Option<Value> {
    let mut parts = text.split(',');
    let (all, mut except) = (parts.next()?, Map::new());
    for part in parts {
        let (name, own) = part.split_once('=')?;
        if except.insert(name.into(), own.into()).is_some() {
            return None;
        }
    }
    let own = json!({"all": all, "except": except});
    ai(&own).map(|_| own)
}

/// [`ai_argument`] で読める形
pub fn ai_words(own: &Ai) -> String {
    let except = own.except();
    let except = except.map(|(name, own)| format!(",{}={}", name.as_str(), own.name()));
    own.all().name().to_owned() + &except.collect::<String>()
}

/// 参照の並び。`name` は、断る文に出す、渡した所の名前
pub fn refs(name: &str, all: &[String]) -> Result<Vec<Ref>, Refusal> {
    let read = |(own, at): (&String, usize)| {
        let bad = || Refusal::invalid(format!("参照の書き方が違う（{name} の{at}番目）"));
        Ref::parse(own).ok_or_else(bad)
    };
    all.iter().zip(1..).map(read).collect()
}

/// 操作の項目。読んだものから取り除き、残ったものを知らない項目として断る
#[derive(Default)]
pub struct Fields(Map<String, Value>);

impl Fields {
    pub fn new(own: Map<String, Value>) -> Self {
        Self(own)
    }

    pub fn parse(text: &str) -> Result<Self, Refusal> {
        match serde_json::from_str(text) {
            Ok(Strict(Value::Object(own))) => Ok(Self(own)),
            Ok(_) => Err(Refusal::invalid("入力が、JSONのオブジェクトではない")),
            Err(_) => Err(Refusal::invalid(
                "入力がJSONとして読めないか、同じ項目が二度ある",
            )),
        }
    }

    /// 引数で渡された項目を足す
    pub fn put(&mut self, name: &'static str, value: Value) -> Result<(), Refusal> {
        match self.0.insert(name.into(), value) {
            None => Ok(()),
            Some(_) => Err(Refusal::invalid(format!(
                "同じ項目が、引数と --input の両方にある: {name}"
            ))),
        }
    }

    /// 入力の全体。同じ操作IDの送り直しで、内容が同じかを比べる
    pub fn value(&self) -> Value {
        self.0.clone().into()
    }

    pub fn finish(self) -> Result<(), Refusal> {
        match self.0.is_empty() {
            true => Ok(()),
            false => Err(Refusal::invalid("知らない項目がある")),
        }
    }

    pub fn read<T>(
        &mut self,
        name: &'static str,
        read: impl FnOnce(&Value) -> Option<T>,
    ) -> Result<Option<T>, Refusal> {
        let bad = || Refusal::invalid(format!("項目の形が違う: {name}"));
        let value = self.0.remove(name);
        value.map(|own| read(&own).ok_or_else(bad)).transpose()
    }

    pub fn text(&mut self, name: &'static str) -> Result<Option<String>, Refusal> {
        self.read(name, |own| own.as_str().map(Into::into))
    }

    /// 判断した人が渡されたか
    pub fn decided(&mut self) -> bool {
        self.0.remove(DECIDED_BY).is_some()
    }

    /// 本人だけが行う操作で、判断した人が渡されていれば、`reason` で断る
    pub fn alone(&mut self, reason: Reason) -> Result<(), Refusal> {
        match self.decided() {
            true => Err(Refusal::from(reason).for_someone()),
            false => Ok(()),
        }
    }

    /// WMHのActor。`wmh:actor/<ID>` だけを受ける
    pub fn actor(&mut self, name: &'static str) -> Result<Option<Ulid>, Refusal> {
        self.read(name, |own| match Claim::parse(own.as_str()?) {
            Ok(Claim::Wmh(id)) => Some(id),
            _ => None,
        })
    }
}
