//! 変化を、ほかの製品に返す（`docs/detail.md` の8章「変化を返す」）。

use std::thread::sleep;
use std::time::{Duration, Instant};

use kbp_rules::actors::Actors;
use kbp_rules::change::EventKind;
use kbp_store::{Position, Told, Tolds};
use serde_json::{Value, json};

use super::page::{Hidden, limit};
use super::read::writer;
use crate::call::Call;
use crate::refusal::Refusal;
use crate::reply::Reply;
use crate::stamp::rfc3339;

/// `--wait` の上限の秒数
const MOST_WAIT: u64 = 3600;
/// 待つ間に、自分のDBを見る間隔
const LOOK: Duration = Duration::from_millis(500);
/// 待つ間に、ほかの製品の変化を読む間隔
const CATCH_UP: Duration = Duration::from_secs(20);
/// 約束の `changes` にある種類
const KINDS: [EventKind; 3] = [EventKind::Visibility, EventKind::Redacted, EventKind::State];

/// 位置の後の変化。`--after` がなければ、今の位置だけを返す。だれに返すときも、先に、ほかの製品の変化を読んで伝える
pub fn changes(call: &Call) -> Result<Reply, Refusal> {
    let after = call.args.read("after", Position::parse)?;
    let kinds = call.args.read("type", |own| {
        let kind = |own| EventKind::from_name(own).filter(|own| KINDS.contains(own));
        own.split(',').map(kind).collect::<Option<Vec<_>>>()
    })?;
    let wait = call.args.read("wait", |own| {
        own.parse().ok().filter(|own| *own <= MOST_WAIT)
    })?;
    let limit = limit(call)?;
    if wait.is_some() && after.is_none() {
        return Err(Refusal::invalid("--wait には、--after が要る"));
    }
    let store = call.store()?;
    let actors = store.actors()?;
    let reader = call.reader(&actors)?;
    let mut stale = Vec::new();
    let mut catch_up = || {
        stale = call.catch_up(&store, &actors, &reader, &[])?;
        Ok(())
    };
    let uncounted = kinds.is_some();
    let Some(after) = after else {
        catch_up()?;
        return Ok(Reply {
            warnings: stale,
            uncounted,
            ..Reply::new(json!({"position": store.position()?.to_string(), "items": []}))
        });
    };
    let kinds = kinds.unwrap_or(KINDS.into());
    let read = |after| Ok(store.changes_for(&reader, after, &kinds, limit)?);
    let wait = Duration::from_secs(wait.unwrap_or(0));
    let mut begun = false;
    let mut again = || {
        // 待つ残りは、読む回ごとに数え直す
        if std::mem::replace(&mut begun, true) {
            call.renew();
        }
        catch_up()
    };
    let found = watch(after, wait, Instant::now, sleep, &mut again, read)?;
    // 担当は、待つ間に足されることがある
    let actors = store.actors()?;
    let items: Vec<_> = found.items.iter().map(|own| item(own, &actors)).collect();
    let position = found.position.to_string();
    Ok(Reply {
        warnings: stale,
        limited: found.limited,
        withheld: found.withheld,
        uncounted,
        next: (found.limited > 0).then(|| position.clone()),
        ..Reply::new(json!({"position": position, "items": items}))
    })
}

/// 返せる変化があるか、`wait` を過ぎるまで、間を置いて `read` で見る。ほかの製品の変化は `catch_up` で読み、答える直前にも読む。
///
/// 見るたびに読み終えるので、待っている間は、鍵も読みの取引も持たない。見せられない変化では、終わらない
fn watch(
    mut after: Position,
    wait: Duration,
    now: impl Fn() -> Instant,
    sleep: impl Fn(Duration),
    catch_up: &mut dyn FnMut() -> Result<(), Refusal>,
    read: impl Fn(Position) -> Result<Tolds, Refusal>,
) -> Result<Tolds, Refusal> {
    let start = now();
    let (deadline, mut due) = (start + wait, start);
    let mut withheld = 0;
    loop {
        let last = now() >= deadline;
        let fresh = last || now() >= due;
        let caught = match fresh {
            true => {
                due = now() + CATCH_UP;
                catch_up()
            }
            false => Ok(()),
        };
        match caught.and_then(|()| read(after)) {
            Ok(mut found) if last || fresh && !found.items.is_empty() => {
                found.withheld += withheld;
                return Ok(found);
            }
            Ok(found) if !found.items.is_empty() => {
                due = now();
                continue;
            }
            Ok(found) => (after, withheld) = (found.position, withheld + found.withheld),
            // ほかの書き込みと重なっただけなら、次に見る
            Err(busy) if busy.code == "busy" && !last => due = due.min(now() + LOOK),
            Err(other) => return Err(other),
        }
        sleep(LOOK.min(deadline.saturating_duration_since(now())));
    }
}

fn item(own: &Told, actors: &Actors) -> Value {
    let mut hidden = Hidden::default();
    let mut item = json!({
        "ref": own.obj.to_string(), "type": own.kind.name(),
        "source": hidden.one("source", &own.source),
        "actor": own.by.map(|own| writer(own, actors)),
        "op": own.op.to_string(), "at": rfc3339(own.at),
    });
    hidden.put(&mut item);
    item
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use kbp_rules::ids::{Time, Ulid};
    use kbp_rules::objects::Obj;

    use super::*;

    fn found(items: usize, withheld: usize, seq: u64) -> Result<Tolds, Refusal> {
        let generation = Ulid::from_bits(1);
        let one = |_| Told {
            kind: EventKind::State,
            obj: Obj::entry(generation),
            source: None,
            by: None,
            op: generation,
            at: Time(0),
        };
        Ok(Tolds {
            items: (0..items).map(one).collect(),
            position: Position { generation, seq },
            limited: 0,
            withheld,
        })
    }

    fn refusal(code: &'static str) -> Refusal {
        Refusal::new(code, "")
    }

    /// したこと。ミリ秒と、読んだ位置（ほかの製品なら `None`）
    type Log = Vec<(u128, Option<u64>)>;

    /// 時計を進めながら待つ。`read` には、過ぎた時間を渡す
    fn run(
        wait: u64,
        catch_up: impl Fn(Duration) -> Result<(), Refusal>,
        read: impl Fn(Duration) -> Result<Tolds, Refusal>,
    ) -> (Result<(usize, usize), &'static str>, Log) {
        let (begun, passed) = (Instant::now(), Cell::new(Duration::ZERO));
        let log = RefCell::new(Vec::new());
        let note = |own| log.borrow_mut().push((passed.get().as_millis(), own));
        let mut again = || {
            note(None);
            catch_up(passed.get())
        };
        let own = watch(
            found(0, 0, 0).unwrap_or_else(|_| unreachable!()).position,
            Duration::from_secs(wait),
            || begun + passed.get(),
            |long| passed.set(passed.get() + long),
            &mut again,
            |after| {
                note(Some(after.seq));
                read(passed.get())
            },
        );
        let own = own.map(|own| (own.items.len(), own.withheld));
        (own.map_err(|own| own.code), log.into_inner())
    }

    const SECOND: Duration = Duration::from_secs(1);

    /// 待たなくても、ほかの製品の変化を読んでから答える
    #[test]
    fn without_waiting_it_looks_once() {
        let (own, log) = run(0, |_| Ok(()), |_| found(0, 2, 5));
        assert_eq!((own, log), (Ok((0, 2)), vec![(0, None), (0, Some(0))]));
    }

    /// 見せられない変化では終わらず、件数だけを足す。見つけたら、ほかの製品の変化を読み、同じ所からもう一度見て答える
    #[test]
    fn waiting_ends_for_what_can_be_told_after_reading_the_others() {
        let read = |at| match at {
            own if own < SECOND => found(0, 1, 5),
            _ => found(1, 1, 9),
        };
        let (own, log) = run(60, |_| Ok(()), read);
        assert_eq!(own, Ok((1, 3)));
        let looked = [(0, None), (0, Some(0)), (500, Some(5)), (1000, Some(5))];
        assert_eq!(
            log,
            [&looked[..], &[(1000, None), (1000, Some(5))]].concat()
        );
    }

    /// ほかの製品は20秒ごとと、終わりに読む
    #[test]
    fn waiting_reads_the_others_at_times() {
        let (own, log) = run(50, |_| Ok(()), |_| found(0, 0, 0));
        assert_eq!(own, Ok((0, 0)));
        let read: Vec<_> = log.iter().filter(|own| own.1.is_none()).collect();
        let at: Vec<_> = read.iter().map(|own| own.0).collect();
        assert_eq!(at, [0, 20_000, 40_000, 50_000]);
        assert_eq!(log.len(), 4 + 101);
    }

    /// 混んでいれば、すぐ次に見る。待つ間が過ぎれば、変化がないとは言わずに断る。ほかの断りでは、すぐに終わる
    #[test]
    fn waiting_goes_on_through_busy_only() {
        let late = |own: Result<Tolds, Refusal>| {
            move |at| {
                if at < SECOND {
                    Err(refusal("busy"))
                } else {
                    own_of(&own)
                }
            }
        };
        fn own_of(own: &Result<Tolds, Refusal>) -> Result<Tolds, Refusal> {
            match own {
                Ok(own) => found(own.items.len(), own.withheld, own.position.seq),
                Err(own) => Err(refusal(own.code)),
            }
        }
        assert_eq!(run(9, |_| Ok(()), late(found(1, 0, 3))).0, Ok((1, 0)));
        let (own, log) = run(9, |_| Ok(()), late(Err(refusal("resync"))));
        assert_eq!((own, log.last().unwrap().0), (Err("resync"), 1000));
        assert_eq!(run(1, |_| Ok(()), |_| Err(refusal("busy"))).0, Err("busy"));
        // 厳しくなったことを保存できない間は、答えない
        let busy = |at| {
            if at < SECOND {
                Err(refusal("busy"))
            } else {
                Ok(())
            }
        };
        let (own, log) = run(9, busy, |_| found(1, 0, 3));
        assert_eq!((own, log.last().unwrap()), (Ok((1, 0)), &(1000, Some(0))));
    }
}
