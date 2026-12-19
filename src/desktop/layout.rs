//! Where each desktop icon goes in a tidy-up.
//!
//! The desktop is a grid of cells. Games and Apps fill columns from the left
//! edge, each group starting a new column. Links, Folders and Other fill
//! columns from the right edge the same way. The columns in the middle of
//! the display are kept clear.

use super::group::Group;

/// A cell on the desktop grid: column from the left, row from the top.
pub type Cell = (usize, usize);

/// One icon to place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    /// What identifies the icon; unique, and returned with its cell.
    pub id: String,
    /// The name under the icon, which decides its order within its group.
    pub name: String,
    pub group: Group,
}

/// The desktop's grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridSpec {
    pub columns: usize,
    pub rows: usize,
    /// Columns left empty unless the icons cannot fit without them.
    pub reserved: Vec<usize>,
}

impl GridSpec {
    /// A grid that keeps its two middle columns clear, when it is wide
    /// enough for that to leave room on both sides.
    pub fn new(columns: usize, rows: usize) -> Self {
        let reserved = if columns >= 6 {
            vec![columns / 2 - 1, columns / 2]
        } else {
            Vec::new()
        };
        Self {
            columns,
            rows,
            reserved,
        }
    }
}

const LEFT: [Group; 2] = [Group::Games, Group::Apps];
const RIGHT: [Group; 3] = [Group::Links, Group::Folders, Group::Other];

/// The ids of the icons in `group`, in name order without regard to case.
/// Icons with the same name are ordered by id so the result is stable.
fn members(icons: &[Icon], group: Group) -> Vec<&str> {
    let mut found: Vec<&Icon> = icons.iter().filter(|icon| icon.group == group).collect();
    found.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    found.into_iter().map(|icon| icon.id.as_str()).collect()
}

/// Columns a group of `count` icons needs.
fn columns_for(count: usize, rows: usize) -> usize {
    count.div_ceil(rows.max(1))
}

/// Lays the groups out with each one starting its own column. Returns `None`
/// when they do not fit beside the reserved columns.
fn grouped(icons: &[Icon], grid: &GridSpec) -> Option<Vec<(String, Cell)>> {
    let usable = |column: usize| !grid.reserved.contains(&column);
    let mut placed = Vec::new();
    let mut taken = vec![false; grid.columns];

    // Left side, moving right.
    let mut column = 0;
    for group in LEFT {
        let names = members(icons, group);
        for chunk in names.chunks(grid.rows.max(1)) {
            while column < grid.columns && !usable(column) {
                column += 1;
            }
            if column >= grid.columns {
                return None;
            }
            taken[column] = true;
            placed.extend(
                chunk
                    .iter()
                    .enumerate()
                    .map(|(row, name)| ((*name).to_owned(), (column, row))),
            );
            column += 1;
        }
    }

    // Right side, moving left. A group that needs several columns keeps its
    // name order reading left to right.
    let mut edge = grid.columns;
    for group in RIGHT {
        let names = members(icons, group);
        let needed = columns_for(names.len(), grid.rows);
        if needed == 0 {
            continue;
        }
        let mut columns = Vec::new();
        while columns.len() < needed {
            if edge == 0 {
                return None;
            }
            edge -= 1;
            if !usable(edge) {
                continue;
            }
            if taken[edge] {
                return None;
            }
            taken[edge] = true;
            columns.push(edge);
        }
        columns.reverse();
        for (chunk, column) in names.chunks(grid.rows.max(1)).zip(columns) {
            placed.extend(
                chunk
                    .iter()
                    .enumerate()
                    .map(|(row, name)| ((*name).to_owned(), (column, row))),
            );
        }
    }
    Some(placed)
}

/// Fills cells column by column from the left with every group in order and
/// no gaps between groups. Icons that do not fit are left out.
fn packed(icons: &[Icon], grid: &GridSpec, use_reserved: bool) -> Vec<(String, Cell)> {
    let cells = (0..grid.columns)
        .filter(|column| use_reserved || !grid.reserved.contains(column))
        .flat_map(|column| (0..grid.rows).map(move |row| (column, row)));
    Group::ALL
        .iter()
        .flat_map(|group| members(icons, *group))
        .zip(cells)
        .map(|(name, cell)| (name.to_owned(), cell))
        .collect()
}

/// Decides where every icon goes, returning each icon's id with its cell.
///
/// Normally each group starts a new column and the middle columns stay
/// clear. If that does not fit, the groups are packed together; if that
/// still does not fit, the middle columns are used too. An icon is left out
/// of the result only when the grid has fewer cells than there are icons.
pub fn plan(icons: &[Icon], grid: &GridSpec) -> Vec<(String, Cell)> {
    if grid.columns == 0 || grid.rows == 0 {
        return Vec::new();
    }
    if let Some(placed) = grouped(icons, grid) {
        return placed;
    }
    let tight = packed(icons, grid, false);
    if tight.len() == icons.len() {
        return tight;
    }
    packed(icons, grid, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn icon(name: &str, group: Group) -> Icon {
        Icon {
            id: name.to_owned(),
            name: name.to_owned(),
            group,
        }
    }

    fn icons(spec: &[(&str, Group)]) -> Vec<Icon> {
        spec.iter()
            .map(|(name, group)| icon(name, *group))
            .collect()
    }

    fn cell_of(placed: &[(String, Cell)], name: &str) -> Cell {
        placed
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, cell)| *cell)
            .unwrap_or_else(|| panic!("{name} was not placed"))
    }

    fn many(prefix: &str, count: usize, group: Group) -> Vec<Icon> {
        (0..count)
            .map(|i| icon(&format!("{prefix}{i:02}"), group))
            .collect()
    }

    #[test]
    fn the_two_middle_columns_are_reserved_on_a_wide_grid() {
        assert_eq!(GridSpec::new(10, 4).reserved, [4, 5]);
        assert_eq!(GridSpec::new(11, 4).reserved, [4, 5]);
        assert!(GridSpec::new(5, 4).reserved.is_empty());
    }

    #[test]
    fn games_then_apps_fill_from_the_left_each_starting_a_column() {
        let placed = plan(
            &icons(&[
                ("Zork", Group::Games),
                ("brave", Group::Apps),
                ("Raft", Group::Games),
                ("Discord", Group::Apps),
            ]),
            &GridSpec::new(10, 4),
        );
        assert_eq!(cell_of(&placed, "Raft"), (0, 0));
        assert_eq!(cell_of(&placed, "Zork"), (0, 1));
        // Apps start a new column, in name order without regard to case.
        assert_eq!(cell_of(&placed, "brave"), (1, 0));
        assert_eq!(cell_of(&placed, "Discord"), (1, 1));
    }

    #[test]
    fn a_group_taller_than_the_grid_continues_in_the_next_column() {
        let placed = plan(&many("g", 6, Group::Games), &GridSpec::new(10, 4));
        assert_eq!(cell_of(&placed, "g03"), (0, 3));
        assert_eq!(cell_of(&placed, "g04"), (1, 0));
        assert_eq!(cell_of(&placed, "g05"), (1, 1));
    }

    #[test]
    fn links_folders_and_other_fill_from_the_right() {
        let placed = plan(
            &icons(&[
                ("Docs", Group::Links),
                ("Stuff", Group::Folders),
                ("Archive", Group::Folders),
                ("Recycle Bin", Group::Other),
            ]),
            &GridSpec::new(10, 4),
        );
        assert_eq!(cell_of(&placed, "Docs"), (9, 0));
        assert_eq!(cell_of(&placed, "Archive"), (8, 0));
        assert_eq!(cell_of(&placed, "Stuff"), (8, 1));
        assert_eq!(cell_of(&placed, "Recycle Bin"), (7, 0));
    }

    #[test]
    fn a_wide_right_hand_group_reads_left_to_right() {
        let placed = plan(&many("f", 6, Group::Folders), &GridSpec::new(10, 4));
        assert_eq!(cell_of(&placed, "f00"), (8, 0));
        assert_eq!(cell_of(&placed, "f03"), (8, 3));
        assert_eq!(cell_of(&placed, "f04"), (9, 0));
    }

    #[test]
    fn the_middle_columns_stay_clear_when_there_is_room() {
        let mut all = many("a", 14, Group::Apps);
        all.extend(many("f", 6, Group::Folders));
        let grid = GridSpec::new(10, 4);
        let placed = plan(&all, &grid);
        assert_eq!(placed.len(), 20);
        assert!(
            placed
                .iter()
                .all(|(_, (column, _))| !grid.reserved.contains(column))
        );
    }

    #[test]
    fn groups_are_packed_together_before_the_middle_is_used() {
        // 8 usable columns of 2 rows hold 16 icons. Five groups of 3 need
        // 10 columns when each starts its own, so they must be packed.
        let mut all = Vec::new();
        for (prefix, group) in [
            ("g", Group::Games),
            ("a", Group::Apps),
            ("l", Group::Links),
            ("f", Group::Folders),
            ("o", Group::Other),
        ] {
            all.extend(many(prefix, 3, group));
        }
        let grid = GridSpec::new(10, 2);
        let placed = plan(&all, &grid);
        assert_eq!(placed.len(), 15);
        assert!(
            placed
                .iter()
                .all(|(_, (column, _))| !grid.reserved.contains(column))
        );
        // Packed order follows the groups: games first, then apps straight after.
        assert_eq!(cell_of(&placed, "g00"), (0, 0));
        assert_eq!(cell_of(&placed, "g02"), (1, 0));
        assert_eq!(cell_of(&placed, "a00"), (1, 1));
    }

    #[test]
    fn the_middle_is_used_only_when_nothing_else_fits() {
        // 20 cells in all, 16 outside the middle: 18 icons need the middle.
        let grid = GridSpec::new(10, 2);
        let placed = plan(&many("a", 18, Group::Apps), &grid);
        assert_eq!(placed.len(), 18);
        assert!(
            placed
                .iter()
                .any(|(_, (column, _))| grid.reserved.contains(column))
        );
    }

    #[test]
    fn no_two_icons_share_a_cell_and_every_icon_is_placed() {
        let mut all = many("g", 9, Group::Games);
        all.extend(many("a", 26, Group::Apps));
        all.extend(many("l", 2, Group::Links));
        all.extend(many("f", 2, Group::Folders));
        all.extend(many("o", 3, Group::Other));
        for grid in [
            GridSpec::new(33, 18),
            GridSpec::new(10, 6),
            GridSpec::new(7, 6),
        ] {
            let placed = plan(&all, &grid);
            assert_eq!(placed.len(), all.len(), "{grid:?}");
            let cells: HashSet<Cell> = placed.iter().map(|(_, cell)| *cell).collect();
            assert_eq!(cells.len(), placed.len(), "{grid:?}");
            assert!(
                placed
                    .iter()
                    .all(|(_, (column, row))| *column < grid.columns && *row < grid.rows),
                "{grid:?}"
            );
        }
    }

    #[test]
    fn icons_with_the_same_name_are_both_placed_in_a_stable_order() {
        let twins = [
            Icon {
                id: r"C:\Users\Public\Desktop\Brave.lnk".into(),
                name: "Brave".into(),
                group: Group::Apps,
            },
            Icon {
                id: r"C:\Users\me\Desktop\Brave.lnk".into(),
                name: "Brave".into(),
                group: Group::Apps,
            },
        ];
        let placed = plan(&twins, &GridSpec::new(10, 4));
        assert_eq!(cell_of(&placed, &twins[0].id), (0, 0));
        assert_eq!(cell_of(&placed, &twins[1].id), (0, 1));
    }

    #[test]
    fn a_grid_too_small_places_what_it_can() {
        let placed = plan(&many("a", 10, Group::Apps), &GridSpec::new(2, 3));
        assert_eq!(placed.len(), 6);
        assert!(plan(&many("a", 3, Group::Apps), &GridSpec::new(0, 5)).is_empty());
    }
}
