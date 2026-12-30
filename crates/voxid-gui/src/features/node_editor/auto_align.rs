//! Automatic alignment of the node editor (root ADRs 0045, 0065, 0120, 0297).
//!
//! Cards go into columns, edges that cross a column reserve a lane in it, and each row puts the
//! connected ports of its cards and lanes at one height.

use super::*;

/// Beyond this many cards and lanes, the columns keep the order they had before.
pub(super) const ORDER_SEARCH_LIMIT: usize = 256;
/// Passes over the columns that look for an order with fewer crossings.
const ORDER_PASSES: usize = 4;
const LANE_GAP_PX: f32 = 16.0;

/// A node outside the groups, or a group.
struct Card {
    place: CardPlace,
    current_y: f32,
    width: f32,
    /// Drawn top and bottom, from the saved position.
    top: f32,
    bottom: f32,
    column: usize,
    /// Cards without edges stay at the bottom of their column.
    connected: bool,
}

#[derive(Clone, Copy)]
enum CardPlace {
    Node(usize),
    Group(usize),
}

/// One step of an edge between neighboring columns, from an item to another. An item is a card, or
/// a lane when its index is not below the number of cards.
#[derive(Clone, Copy)]
struct Joint {
    from: usize,
    to: usize,
    /// Height of the port, from the saved position of the card.
    from_port: f32,
    to_port: f32,
}

/// The cards, the lanes, and the joints between neighboring columns.
pub(super) struct Layers {
    cards: Vec<Card>,
    /// Column of each item.
    column: Vec<usize>,
    column_count: usize,
    joints: Vec<Joint>,
    /// Joints that enter and leave each item.
    incoming: Vec<Vec<usize>>,
    outgoing: Vec<Vec<usize>>,
}

/// Items of each column, from top to bottom.
pub(super) type Order = Vec<Vec<usize>>;

/// Applies a non-overlapping layered layout to `graph`, treating groups as single endpoints and
/// restacking the members of each group. Returns `true` if any position changed.
pub fn apply_auto_align_layout(graph: &mut AudioGraphConfig) -> bool {
    let layers = Layers::new(graph);
    if layers.cards.is_empty() {
        return false;
    }
    let order = layers.settled_order();
    let y = layers.heights(&order);
    let x = layers.column_x();

    let positions = |graph: &AudioGraphConfig| -> Vec<NodePosition> {
        let nodes = graph.nodes.iter().map(|node| node.position);
        nodes
            .chain(graph.node_groups.iter().map(|group| group.position))
            .collect()
    };
    let before = positions(graph);
    for (index, card) in layers.cards.iter().enumerate() {
        let position = NodePosition {
            x: x[card.column],
            y: y[index],
        };
        match card.place {
            CardPlace::Node(node) => graph.nodes[node].position = position,
            CardPlace::Group(group) => graph.node_groups[group].position = position,
        }
    }
    for group in &graph.node_groups {
        layout_group_members(group, &mut graph.nodes);
    }
    before != positions(graph)
}

/// Computes the positions that [`apply_auto_align_layout`] gives to the nodes and groups.
pub fn compute_auto_align_positions(graph: &AudioGraphConfig) -> BTreeMap<String, NodePosition> {
    let mut aligned = graph.clone();
    apply_auto_align_layout(&mut aligned);
    let nodes = aligned.nodes.into_iter().map(|n| (n.id, n.position));
    let groups = aligned.node_groups.into_iter().map(|g| (g.id, g.position));
    nodes.chain(groups).collect()
}

impl Layers {
    pub(super) fn new(graph: &AudioGraphConfig) -> Self {
        let view = GraphView::new((0.0, 0.0), 1.0, 1.0);
        let origin = NodePosition { x: 0.0, y: 0.0 };
        // Measured at the origin, so that the sizes do not depend on the saved positions.
        let mut measured = graph.clone();
        for node in &mut measured.nodes {
            node.position = origin;
        }
        for group in &mut measured.node_groups {
            group.position = origin;
            layout_group_members(group, &mut measured.nodes);
        }

        type Ports = (&'static [&'static str], &'static [&'static str]);
        let mut found: Vec<(&str, CardPlace, f32, CardGeometry, Ports)> = Vec::new();
        for (index, node) in graph.nodes.iter().enumerate() {
            if !is_node_in_any_group(&node.id, &graph.node_groups) {
                found.push((
                    &node.id,
                    CardPlace::Node(index),
                    node.position.y,
                    node_card_layout(&measured.nodes[index], false, view),
                    node.kind.ports(),
                ));
            }
        }
        for (index, group) in graph.node_groups.iter().enumerate() {
            let bounds = compute_group_bounds(&measured.node_groups[index], &measured.nodes)
                .unwrap_or((0.0, 0.0, GROUP_EMPTY_WIDTH, GROUP_EMPTY_HEIGHT));
            found.push((
                &group.id,
                CardPlace::Group(index),
                group.position.y,
                group_card_layout(bounds, view),
                derive_group_kind(group, &graph.nodes).ports(),
            ));
        }
        found.sort_by(|a, b| a.0.cmp(b.0));

        let index_of: BTreeMap<&str, usize> = found
            .iter()
            .enumerate()
            .map(|(index, card)| (card.0, index))
            .collect();
        // The order of the list in the file and the enabled state do not matter.
        let edges: Vec<(usize, usize, &GraphPortRef, &GraphPortRef)> = graph
            .edges
            .iter()
            .map(|edge| (&edge.from, &edge.to))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|(from, to)| {
                let ends = (
                    *index_of.get(from.node_id.as_str())?,
                    *index_of.get(to.node_id.as_str())?,
                );
                (ends.0 != ends.1).then_some((ends.0, ends.1, from, to))
            })
            .collect();
        let columns = card_columns(
            &found.iter().map(|card| card.4).collect::<Vec<_>>(),
            &edges.iter().map(|e| (e.0, e.1)).collect::<Vec<_>>(),
        );

        let mut layers = Self {
            cards: found
                .iter()
                .enumerate()
                .map(|(index, (_, place, current_y, geometry, _))| Card {
                    place: *place,
                    current_y: *current_y,
                    width: geometry.rect.2,
                    top: geometry.rect.1,
                    bottom: geometry.rect.1 + geometry.rect.3,
                    column: columns[index],
                    connected: edges.iter().any(|e| e.0 == index || e.1 == index),
                })
                .collect(),
            column_count: columns.iter().max().map_or(0, |last| last + 1),
            column: columns,
            joints: Vec::new(),
            incoming: vec![Vec::new(); found.len()],
            outgoing: vec![Vec::new(); found.len()],
        };
        let port_height = |card: usize, direction: PortChipDirection, name: &str| {
            let (_, _, _, geometry, (inputs, outputs)) = &found[card];
            let ports = match direction {
                PortChipDirection::Input => inputs,
                PortChipDirection::Output => outputs,
            };
            let row = ports.iter().position(|port| *port == name).unwrap_or(0);
            geometry.port(direction, row, name).0.1
        };
        for (from, to, from_port, to_port) in edges {
            layers.add_edge(
                (
                    from,
                    port_height(from, PortChipDirection::Output, &from_port.port),
                ),
                (to, port_height(to, PortChipDirection::Input, &to_port.port)),
            );
        }
        layers
    }

    /// Adds the joints of an edge that runs to the right, with a lane in each column between.
    fn add_edge(&mut self, from: (usize, f32), to: (usize, f32)) {
        let (first, last) = (self.column[from.0], self.column[to.0]);
        if first >= last {
            return;
        }
        let mut previous = from;
        for column in (first + 1)..last {
            let lane = (self.column.len(), 0.0);
            self.column.push(column);
            self.incoming.push(Vec::new());
            self.outgoing.push(Vec::new());
            self.add_joint(previous, lane);
            previous = lane;
        }
        self.add_joint(previous, to);
    }

    fn add_joint(&mut self, from: (usize, f32), to: (usize, f32)) {
        self.outgoing[from.0].push(self.joints.len());
        self.incoming[to.0].push(self.joints.len());
        self.joints.push(Joint {
            from: from.0,
            to: to.0,
            from_port: from.1,
            to_port: to.1,
        });
    }

    fn is_card(&self, item: usize) -> bool {
        item < self.cards.len()
    }

    /// Number of cards and lanes.
    pub(super) fn item_count(&self) -> usize {
        self.column.len()
    }

    fn column_x(&self) -> Vec<f32> {
        let mut widest = vec![0.0_f32; self.column_count];
        for card in &self.cards {
            widest[card.column] = widest[card.column].max(card.width);
        }
        widest
            .iter()
            .scan(AUTO_ALIGN_START_X, |next, width| {
                let x = *next;
                let step = AUTO_ALIGN_COL_PITCH_X.max(width + AUTO_ALIGN_MIN_HORIZONTAL_GAP_PX);
                *next = ceil_to_grid(x + step, NODE_GRID_SNAP_PX);
                Some(x)
            })
            .collect()
    }

    /// The cards by their height before the alignment, with the lanes added.
    pub(super) fn initial_order(&self) -> Order {
        let mut order = vec![Vec::new(); self.column_count];
        for (index, card) in self.cards.iter().enumerate() {
            order[card.column].push(index);
        }
        for column in &mut order {
            // The indices follow the ids.
            column.sort_by(|&a, &b| {
                let (a_card, b_card) = (&self.cards[a], &self.cards[b]);
                b_card
                    .connected
                    .cmp(&a_card.connected)
                    .then_with(|| a_card.current_y.total_cmp(&b_card.current_y))
                    .then_with(|| a.cmp(&b))
            });
        }
        self.with_lanes(order)
    }

    /// Changes the initial order while that lowers the number of crossings.
    pub(super) fn settled_order(&self) -> Order {
        let mut best = self.initial_order();
        if self.item_count() > ORDER_SEARCH_LIMIT {
            return best;
        }
        let mut fewest = self.crossings(&best);
        while fewest > 0 {
            let better = (0..ORDER_PASSES)
                .scan(best.clone(), |order, pass| {
                    *order = self.with_lanes(self.swept(order, pass % 2 == 0));
                    Some(order.clone())
                })
                .map(|order| (self.crossings(&order), order))
                .find(|(crossings, _)| *crossings < fewest);
            let Some((crossings, order)) = better else {
                break;
            };
            (fewest, best) = (crossings, order);
        }
        best
    }

    /// Sorts each column by the mean rank of the neighbors on one side.
    fn swept(&self, order: &Order, to_the_right: bool) -> Order {
        let mut order = order.clone();
        let mut rank = self.ranks(&order);
        let last = self.column_count.saturating_sub(1);
        let columns: Vec<usize> = if to_the_right {
            (1..=last).collect()
        } else {
            (0..last).rev().collect()
        };
        for column in columns {
            let key = |item: usize| {
                let neighbors = self.neighbors(item, to_the_right);
                let count = neighbors.clone().count();
                if count == 0 {
                    rank[item] as f32
                } else {
                    neighbors.map(|n| rank[n] as f32).sum::<f32>() / count as f32
                }
            };
            let at_bottom = |item: usize| self.is_card(item) && !self.cards[item].connected;
            let mut keyed: Vec<(bool, f32, usize)> = order[column]
                .iter()
                .map(|&item| (at_bottom(item), key(item), item))
                .collect();
            keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
            order[column] = keyed.into_iter().map(|(_, _, item)| item).collect();
            for (place, &item) in order[column].iter().enumerate() {
                rank[item] = place;
            }
        }
        order
    }

    /// The items joined to `item` in the column to its left or right.
    fn neighbors(&self, item: usize, left: bool) -> impl Iterator<Item = usize> + Clone + '_ {
        let joints = if left {
            &self.incoming[item]
        } else {
            &self.outgoing[item]
        };
        joints.iter().map(move |&joint| {
            let joint = &self.joints[joint];
            if left { joint.from } else { joint.to }
        })
    }

    fn ranks(&self, order: &Order) -> Vec<usize> {
        let mut rank = vec![0; self.item_count()];
        for column in order {
            for (place, &item) in column.iter().enumerate() {
                rank[item] = place;
            }
        }
        rank
    }

    /// Keeps the cards of `order` and puts each lane where it crosses the fewest edges, so that
    /// the result depends on the order of the cards only.
    fn with_lanes(&self, mut order: Order) -> Order {
        let mut lanes = vec![Vec::new(); self.column_count];
        for lane in self.cards.len()..self.item_count() {
            lanes[self.column[lane]].push(lane);
        }
        let mut rank = vec![None; self.item_count()];
        for column in &mut order {
            column.retain(|&item| self.is_card(item));
            for (place, &item) in column.iter().enumerate() {
                rank[item] = Some(place);
            }
        }
        let forth = 0..self.column_count;
        for column in forth.clone().chain(forth.rev()) {
            for &lane in &lanes[column] {
                let items = &mut order[column];
                items.retain(|&item| item != lane);
                items.insert(self.lane_place(items, lane, &rank), lane);
                for (place, &item) in items.iter().enumerate() {
                    rank[item] = Some(place);
                }
            }
        }
        order
    }

    /// The lowest place among those with the fewest crossings. Cards without edges stay below.
    fn lane_place(&self, items: &[usize], lane: usize, rank: &[Option<usize>]) -> usize {
        // Crossings of the lane with the edges of an item above it and below it.
        let costs: Vec<(usize, usize)> = items
            .iter()
            .take_while(|&&item| !self.is_card(item) || self.cards[item].connected)
            .map(|&item| {
                let mut cost = (0, 0);
                for left in [true, false] {
                    let Some(own) = self.neighbors(lane, left).find_map(|n| rank[n]) else {
                        continue;
                    };
                    for other in self.neighbors(item, left).filter_map(|n| rank[n]) {
                        cost.0 += usize::from(other > own);
                        cost.1 += usize::from(other < own);
                    }
                }
                cost
            })
            .collect();
        let mut cost: usize = costs.iter().map(|c| c.1).sum();
        let mut best = (cost, 0);
        for (place, (above, below)) in costs.iter().enumerate() {
            cost = cost + above - below;
            if cost <= best.0 {
                best = (cost, place + 1);
            }
        }
        best.1
    }

    /// Pairs of edges that swap their vertical order between neighboring columns.
    pub(super) fn crossings(&self, order: &Order) -> usize {
        let rank = self.ranks(order);
        let mut steps = vec![Vec::new(); self.column_count];
        for joint in &self.joints {
            steps[self.column[joint.from]].push((rank[joint.from], rank[joint.to]));
        }
        steps
            .iter()
            .map(|pairs| {
                pairs
                    .iter()
                    .enumerate()
                    .map(|(index, a)| {
                        pairs[index + 1..]
                            .iter()
                            .filter(|b| (a.0 < b.0 && a.1 > b.1) || (a.0 > b.0 && a.1 < b.1))
                            .count()
                    })
                    .sum::<usize>()
            })
            .sum()
    }

    /// Height of each item: the saved y of a card, or the y of the edge in a lane.
    fn heights(&self, order: &Order) -> Vec<f32> {
        let rows = self.rows(order);
        let mut y = vec![0.0; self.item_count()];
        let mut above = vec![None; self.item_count()];
        let mut waiting = vec![0; rows.below.len()];
        for column in order {
            for pair in column.windows(2) {
                above[pair[1]] = Some(pair[0]);
            }
        }
        for lower in rows.below.iter().flatten() {
            waiting[*lower] += 1;
        }
        let mut members = vec![Vec::new(); rows.below.len()];
        for &item in order.iter().flatten() {
            members[rows.row[item]].push(item);
        }

        let mut ready: Vec<usize> = (0..waiting.len()).filter(|&r| waiting[r] == 0).collect();
        while let Some(row) = ready.pop() {
            let row_y = members[row]
                .iter()
                .map(|&item| {
                    let lowest_free = above[item].map_or(AUTO_ALIGN_START_Y, |upper: usize| {
                        y[upper] + self.extent(upper).1 + self.gap(upper, item)
                            - self.extent(item).0
                    });
                    lowest_free.max(AUTO_ALIGN_START_Y) - rows.offset[item]
                })
                .fold(f32::NEG_INFINITY, f32::max);
            let row_y = ceil_to_grid(row_y, NODE_GRID_SNAP_PX);
            for &item in &members[row] {
                y[item] = row_y + rows.offset[item];
            }
            for &lower in &rows.below[row] {
                waiting[lower] -= 1;
                if waiting[lower] == 0 {
                    ready.push(lower);
                }
            }
        }
        y
    }

    /// Height of every lane after the alignment.
    #[cfg(test)]
    pub(super) fn lane_heights(&self) -> Vec<f32> {
        self.heights(&self.settled_order())
            .split_off(self.cards.len())
    }

    /// Heights in `aligned` of the ports that join each card to the previous card of its row.
    #[cfg(test)]
    pub(super) fn connected_ports_in_rows(&self, aligned: &AudioGraphConfig) -> Vec<(f32, f32)> {
        let order = self.settled_order();
        let rows = self.rows(&order);
        let saved_y = |card: usize| match self.cards[card].place {
            CardPlace::Node(node) => aligned.nodes[node].position.y,
            CardPlace::Group(group) => aligned.node_groups[group].position.y,
        };
        let joint_in_row = |item: usize| {
            self.incoming[item]
                .iter()
                .map(|&joint| self.joints[joint])
                .filter(|joint| rows.row[joint.from] == rows.row[item])
                .min_by(|a, b| {
                    (a.from_port.total_cmp(&b.from_port))
                        .then_with(|| a.to_port.total_cmp(&b.to_port))
                })
        };
        (0..self.cards.len())
            .filter_map(|card| {
                let last = joint_in_row(card)?;
                let mut first = last;
                while !self.is_card(first.from) {
                    first = joint_in_row(first.from)?;
                }
                Some((
                    saved_y(first.from) + first.from_port,
                    saved_y(card) + last.to_port,
                ))
            })
            .collect()
    }

    /// Drawn top and bottom of an item, from its y.
    fn extent(&self, item: usize) -> (f32, f32) {
        self.cards
            .get(item)
            .map_or((0.0, 0.0), |card| (card.top, card.bottom))
    }

    fn gap(&self, upper: usize, lower: usize) -> f32 {
        if self.is_card(upper) || self.is_card(lower) {
            AUTO_ALIGN_MIN_VERTICAL_GAP_PX
        } else {
            LANE_GAP_PX
        }
    }

    /// Puts an item into the row of its topmost source when it is the topmost target of that
    /// source, unless the rows would then have to be above each other.
    fn rows(&self, order: &Order) -> Rows {
        let rank = self.ranks(order);
        let mut rows = Rows {
            row: vec![0; self.item_count()],
            offset: vec![0.0; self.item_count()],
            below: Vec::new(),
        };
        // Offsets before they are rounded to the grid.
        let mut exact = vec![0.0_f32; self.item_count()];
        for column in order {
            let mut upper: Option<usize> = None;
            for &item in column {
                let source = self.incoming[item]
                    .iter()
                    .map(|&joint| self.joints[joint])
                    .min_by(|a, b| {
                        (rank[a.from].cmp(&rank[b.from]))
                            .then_with(|| a.from_port.total_cmp(&b.from_port))
                            .then_with(|| a.to_port.total_cmp(&b.to_port))
                    })
                    .filter(|joint| {
                        let topmost = self.neighbors(joint.from, false).min_by_key(|&n| rank[n]);
                        topmost == Some(item)
                    })
                    .filter(|joint| {
                        upper.is_none_or(|upper| !rows.reaches(rows.row[joint.from], upper))
                    });
                let row = match source {
                    Some(joint) => {
                        exact[item] = exact[joint.from] + joint.from_port - joint.to_port;
                        rows.offset[item] = if self.is_card(item) {
                            (exact[item] / NODE_GRID_SNAP_PX).round() * NODE_GRID_SNAP_PX
                        } else {
                            exact[item]
                        };
                        rows.row[joint.from]
                    }
                    None => {
                        rows.below.push(BTreeSet::new());
                        rows.below.len() - 1
                    }
                };
                rows.row[item] = row;
                if let Some(upper) = upper {
                    rows.below[upper].insert(row);
                }
                upper = Some(row);
            }
        }
        rows
    }
}

/// Items that have their ports at one height.
struct Rows {
    row: Vec<usize>,
    /// From the height of the row to the y of the item.
    offset: Vec<f32>,
    /// Rows that have to be below each row.
    below: Vec<BTreeSet<usize>>,
}

impl Rows {
    fn reaches(&self, from: usize, to: usize) -> bool {
        let mut seen = vec![false; self.below.len()];
        let mut open = vec![from];
        while let Some(row) = open.pop() {
            if row == to {
                return true;
            }
            if !std::mem::replace(&mut seen[row], true) {
                open.extend(&self.below[row]);
            }
        }
        false
    }
}

/// Column of each card: inputs first, outputs last, and the others by the longest way from the
/// left, then moved next to their nearest target.
fn card_columns(
    ports: &[(&'static [&'static str], &'static [&'static str])],
    edges: &[(usize, usize)],
) -> Vec<usize> {
    let is_middle = |card: usize| !ports[card].0.is_empty() && !ports[card].1.is_empty();
    let mut column: Vec<usize> = (0..ports.len())
        .map(|c| usize::from(is_middle(c)))
        .collect();
    let inner: Vec<(usize, usize)> = edges
        .iter()
        .copied()
        .filter(|&(from, to)| is_middle(from) && is_middle(to))
        .collect();
    let mut waiting = vec![0; ports.len()];
    for &(_, to) in &inner {
        waiting[to] += 1;
    }
    let mut ready: VecDeque<usize> = (0..ports.len())
        .filter(|&card| is_middle(card) && waiting[card] == 0)
        .collect();
    while let Some(card) = ready.pop_front() {
        for &(_, to) in inner.iter().filter(|edge| edge.0 == card) {
            column[to] = column[to].max(column[card] + 1);
            waiting[to] -= 1;
            if waiting[to] == 0 {
                ready.push_back(to);
            }
        }
    }

    let last = column.iter().max().map_or(0, |last| last + 1);
    let is_output = |card: usize| ports[card].1.is_empty();
    for card in (0..ports.len()).filter(|&card| is_output(card)) {
        column[card] = last;
    }
    let mut middle: Vec<usize> = (0..ports.len()).filter(|&card| is_middle(card)).collect();
    middle.sort_by_key(|&card| std::cmp::Reverse(column[card]));
    for card in middle {
        let nearest = edges
            .iter()
            .filter(|edge| edge.0 == card && column[edge.1] > column[card])
            .map(|edge| column[edge.1])
            .min();
        if let Some(nearest) = nearest {
            column[card] = nearest - 1;
        }
    }
    column
}

fn ceil_to_grid(value: f32, grid: f32) -> f32 {
    (value / grid).ceil() * grid
}
