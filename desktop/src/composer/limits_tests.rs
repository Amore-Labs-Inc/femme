//! The limits left of `send`, on a chat on show.

use gpui::TestAppContext;

use super::again_tests::Rig;
use super::limits;
use crate::accounts::model::parse_accounts;

/// Two Claude accounts, the box on `active`.
fn told(active: u32) -> crate::accounts::model::AccountsDoc {
    let account = |n: u32, pct: u32| {
        serde_json::json!({
            "number": n,
            "active": n == active,
            "usage": {"fiveHour": {"pct": pct}, "sevenDay": {"pct": 10}},
        })
    };
    let v = serde_json::json!({"cswap": {"accounts": [account(1, 96), account(2, 3)]}});
    parse_accounts(&v.to_string()).unwrap()
}

#[gpui::test]
fn the_panels_answer_to_a_switch_is_in_the_bar_at_once(cx: &mut TestAppContext) {
    let rig = Rig::new(cx);
    for (active, says) in [(1, ["5h 96%", "7d 10%"]), (2, ["5h 3%", "7d 10%"])] {
        rig.cx
            .update(|_, cx| limits::heard(&rig.net, &told(active), cx));
        let shown = rig.composer.read_with(rig.cx, |c, cx| {
            let limits = c.limits(cx).unwrap();
            limits
                .current()
                .iter()
                .map(|w| w.short())
                .collect::<Vec<_>>()
        });
        assert_eq!(shown, says);
    }
}
