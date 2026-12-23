//! 決まった名前を持つ種類を作る。名前は、DBと約束の形に、そのまま書く。

macro_rules! names {
    ($($(#[$note:meta])* $kind:ident { $($(#[$own:meta])* $value:ident = $text:literal,)+ })+) => {$(
        $(#[$note])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub enum $kind { $($(#[$own])* $value,)+ }

        impl $kind {
            pub const ALL: [Self; [$($text),+].len()] = [$(Self::$value),+];

            pub fn name(self) -> &'static str {
                match self { $(Self::$value => $text,)+ }
            }

            pub fn from_name(name: &str) -> Option<Self> {
                Self::ALL.into_iter().find(|own| own.name() == name)
            }
        }
    )+};
}

pub(crate) use names;
