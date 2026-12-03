use super::*;

impl Ent {
    fn count(&self) -> i32 {
        match &self.kind { Kind::Item { stack, .. } => stack.count, _ => 0 }
    }
}

fn item(eid: i32, kind_item: u32, count: i32, damage: u16, x: f64) -> Ent {
    Ent::new(eid, Uuid::nil(), 0, Kind::Item { stack: Stack::damaged(kind_item, count, damage), pickup_delay: 0, health: 5 }, [x, 0.0, 0.0], [0.0; 3])
}

#[test]
fn merge_only_when_the_total_fits_and_wear_matches() {
    rine_data::init();
    let cobble = crate::game::items::id("minecraft:cobblestone").unwrap();
    let mut ents = Entities::default();
    ents.list = vec![
        item(1, cobble, 40, 0, 0.0),
        item(2, cobble, 20, 0, 0.2), // 40 + 20 fits: absorbed into eid 1
        item(3, cobble, 30, 0, 0.1), // 60 + 30 does not fit
        item(4, cobble, 5, 1, 0.1),  // different wear: no merge
    ];
    let mut cells = Vec::new();
    fill_item_cells(&mut cells, &ents.list);
    let idx = ItemIndex { cells: &cells };
    let mut scratch = Vec::new();
    merge_items(&mut ents, &idx, &mut scratch, true);
    assert_eq!(ents.list[0].count(), 60);
    assert!(ents.list[1].removed);
    assert_eq!(ents.list[2].count(), 30);
    assert!(!ents.list[2].removed);
    assert_eq!(ents.list[3].count(), 5);
    assert!(ents.extra.iter().any(|(eid, _)| *eid == 1));
}
