//! Dynamic balanced AABB BVH with per-axis tight fat boxes for exact
//! crossing-guarded local mesh edits (QEM decimation and isotropic remeshing).

use crate::predicates::{aabb_of_tri, aabb_overlaps};

const NONE: u32 = u32::MAX;

#[derive(Copy, Clone)]
struct BvhNode {
    lo: [f32; 3],
    hi: [f32; 3],
    parent: u32,
    left: u32,  // leaf: tri_id
    right: u32, // leaf: NONE
    height: i32,
}

impl BvhNode {
    #[inline]
    fn is_leaf(&self) -> bool {
        self.right == NONE
    }
}

/// Per-axis fattening: keeps flat triangles razor-thin along their normal axis
/// so coplanar faces do not spuriously overlap unrelated volume triangles,
/// while giving 20% headroom along in-plane axes to minimize BVH churn.
#[inline]
fn aabb_fatten(lo: [f32; 3], hi: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let px = (hi[0] - lo[0]) * 0.20 + 1e-6;
    let py = (hi[1] - lo[1]) * 0.20 + 1e-6;
    let pz = (hi[2] - lo[2]) * 0.20 + 1e-6;
    (
        [lo[0] - px, lo[1] - py, lo[2] - pz],
        [hi[0] + px, hi[1] + py, hi[2] + pz],
    )
}

#[inline]
fn aabb_union(
    lo0: [f32; 3],
    hi0: [f32; 3],
    lo1: [f32; 3],
    hi1: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    (
        [lo0[0].min(lo1[0]), lo0[1].min(lo1[1]), lo0[2].min(lo1[2])],
        [hi0[0].max(hi1[0]), hi0[1].max(hi1[1]), hi0[2].max(hi1[2])],
    )
}

#[inline]
fn aabb_contains(
    outer_lo: [f32; 3],
    outer_hi: [f32; 3],
    inner_lo: [f32; 3],
    inner_hi: [f32; 3],
) -> bool {
    outer_lo[0] <= inner_lo[0]
        && outer_lo[1] <= inner_lo[1]
        && outer_lo[2] <= inner_lo[2]
        && outer_hi[0] >= inner_hi[0]
        && outer_hi[1] >= inner_hi[1]
        && outer_hi[2] >= inner_hi[2]
}

#[inline]
fn aabb_surface_area(lo: [f32; 3], hi: [f32; 3]) -> f32 {
    let dx = hi[0] - lo[0];
    let dy = hi[1] - lo[1];
    let dz = hi[2] - lo[2];
    2.0 * (dx * dy + dy * dz + dz * dx)
}

/// Box2D-style balanced dynamic AABB BVH supporting O(log N) triangle
/// insertion, deletion, in-place refitting, and overlap queries.
pub(crate) struct DynamicBvh {
    nodes: Vec<BvhNode>,
    free_list: Vec<u32>,
    tri_to_leaf: Vec<u32>,
    root: u32,
}

impl DynamicBvh {
    /// Creates an empty BVH.
    pub(crate) fn empty() -> Self {
        Self {
            nodes: Vec::new(),
            free_list: Vec::new(),
            tri_to_leaf: Vec::new(),
            root: NONE,
        }
    }

    /// Builds a balanced initial BVH over all alive triangles.
    pub(crate) fn build(
        verts: &[[f32; 3]],
        tris: &[[u32; 3]],
        tri_alive: &[bool],
    ) -> Self {
        let mut items: Vec<(u32, [f32; 3], [f32; 3], [f32; 3])> =
            Vec::with_capacity(tris.len());
        for (i, t) in tris.iter().enumerate() {
            if !tri_alive[i] {
                continue;
            }
            let tri = [
                verts[t[0] as usize],
                verts[t[1] as usize],
                verts[t[2] as usize],
            ];
            let (lo, hi) = aabb_of_tri(tri);
            let (flo, fhi) = aabb_fatten(lo, hi);
            let c = [
                0.5 * (lo[0] + hi[0]),
                0.5 * (lo[1] + hi[1]),
                0.5 * (lo[2] + hi[2]),
            ];
            items.push((i as u32, flo, fhi, c));
        }
        if items.is_empty() {
            return Self::empty();
        }
        let mut bvh = Self {
            nodes: Vec::with_capacity(2 * items.len()),
            free_list: Vec::new(),
            tri_to_leaf: vec![NONE; tris.len()],
            root: NONE,
        };
        let root = bvh.build_recursive(&mut items, NONE);
        bvh.root = root;
        bvh
    }

    fn build_recursive(
        &mut self,
        items: &mut [(u32, [f32; 3], [f32; 3], [f32; 3])],
        parent: u32,
    ) -> u32 {
        if items.len() == 1 {
            let (tri_id, lo, hi, _) = items[0];
            let idx = self.nodes.len() as u32;
            self.nodes.push(BvhNode {
                lo,
                hi,
                parent,
                left: tri_id,
                right: NONE,
                height: 0,
            });
            self.tri_to_leaf[tri_id as usize] = idx;
            return idx;
        }
        let mut clo = [f32::INFINITY; 3];
        let mut chi = [f32::NEG_INFINITY; 3];
        for &(_, _, _, c) in items.iter() {
            for k in 0..3 {
                clo[k] = clo[k].min(c[k]);
                chi[k] = chi[k].max(c[k]);
            }
        }
        let ext = [chi[0] - clo[0], chi[1] - clo[1], chi[2] - clo[2]];
        let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] {
            0
        } else if ext[1] >= ext[2] {
            1
        } else {
            2
        };
        let mid = items.len() / 2;
        items.select_nth_unstable_by(mid, |a, b| a.3[axis].total_cmp(&b.3[axis]));

        let node_idx = self.nodes.len() as u32;
        self.nodes.push(BvhNode {
            lo: [0.0; 3],
            hi: [0.0; 3],
            parent,
            left: NONE,
            right: NONE,
            height: 0,
        });
        let (left_slice, right_slice) = items.split_at_mut(mid);
        let left = self.build_recursive(left_slice, node_idx);
        let right = self.build_recursive(right_slice, node_idx);
        let (lo, hi) = aabb_union(
            self.nodes[left as usize].lo,
            self.nodes[left as usize].hi,
            self.nodes[right as usize].lo,
            self.nodes[right as usize].hi,
        );
        let height = 1 + self.nodes[left as usize]
            .height
            .max(self.nodes[right as usize].height);
        let n = &mut self.nodes[node_idx as usize];
        n.lo = lo;
        n.hi = hi;
        n.left = left;
        n.right = right;
        n.height = height;
        node_idx
    }

    #[inline]
    fn alloc_node(&mut self, node: BvhNode) -> u32 {
        if let Some(idx) = self.free_list.pop() {
            self.nodes[idx as usize] = node;
            idx
        } else {
            let idx = self.nodes.len() as u32;
            self.nodes.push(node);
            idx
        }
    }

    /// Inserts a newly created triangle into the BVH.
    pub(crate) fn insert_tri(
        &mut self,
        tri_id: u32,
        lo: [f32; 3],
        hi: [f32; 3],
    ) {
        let idx = tri_id as usize;
        if idx >= self.tri_to_leaf.len() {
            self.tri_to_leaf.resize(idx + 1, NONE);
        }
        debug_assert_eq!(self.tri_to_leaf[idx], NONE);
        let (flo, fhi) = aabb_fatten(lo, hi);
        let leaf = self.alloc_node(BvhNode {
            lo: flo,
            hi: fhi,
            parent: NONE,
            left: tri_id,
            right: NONE,
            height: 0,
        });
        self.tri_to_leaf[idx] = leaf;
        self.insert_leaf(leaf);
    }

    /// Removes a deleted triangle from the BVH.
    pub(crate) fn remove_tri(&mut self, tri_id: u32) {
        if (tri_id as usize) >= self.tri_to_leaf.len() {
            return;
        }
        let leaf = self.tri_to_leaf[tri_id as usize];
        if leaf == NONE {
            return;
        }
        self.tri_to_leaf[tri_id as usize] = NONE;
        self.remove_leaf(leaf);
        self.free_list.push(leaf);
    }

    /// Updates a moved triangle's AABB in the BVH.
    pub(crate) fn update_tri(
        &mut self,
        tri_id: u32,
        lo: [f32; 3],
        hi: [f32; 3],
    ) {
        if (tri_id as usize) >= self.tri_to_leaf.len() {
            return;
        }
        let leaf = self.tri_to_leaf[tri_id as usize];
        if leaf == NONE {
            return;
        }
        let n = self.nodes[leaf as usize];
        if aabb_contains(n.lo, n.hi, lo, hi) {
            return;
        }
        let (flo, fhi) = aabb_fatten(lo, hi);
        let old_area = aabb_surface_area(n.lo, n.hi);
        let new_area = aabb_surface_area(flo, fhi);
        if new_area <= 4.0 * old_area + 1e-4 {
            let (ulo, uhi) = aabb_union(n.lo, n.hi, flo, fhi);
            self.nodes[leaf as usize].lo = ulo;
            self.nodes[leaf as usize].hi = uhi;
            let mut cur = self.nodes[leaf as usize].parent;
            while cur != NONE {
                let p = self.nodes[cur as usize];
                if aabb_contains(p.lo, p.hi, ulo, uhi) {
                    break;
                }
                let (plo, phi) = aabb_union(p.lo, p.hi, ulo, uhi);
                self.nodes[cur as usize].lo = plo;
                self.nodes[cur as usize].hi = phi;
                cur = p.parent;
            }
            return;
        }
        self.remove_leaf(leaf);
        self.nodes[leaf as usize].lo = flo;
        self.nodes[leaf as usize].hi = fhi;
        self.nodes[leaf as usize].parent = NONE;
        self.nodes[leaf as usize].height = 0;
        self.insert_leaf(leaf);
    }

    fn insert_leaf(&mut self, leaf: u32) {
        if self.root == NONE {
            self.root = leaf;
            self.nodes[leaf as usize].parent = NONE;
            return;
        }
        let leaf_lo = self.nodes[leaf as usize].lo;
        let leaf_hi = self.nodes[leaf as usize].hi;
        let mut index = self.root;
        while !self.nodes[index as usize].is_leaf() {
            let n = self.nodes[index as usize];
            let area = aabb_surface_area(n.lo, n.hi);
            let (comb_lo, comb_hi) = aabb_union(n.lo, n.hi, leaf_lo, leaf_hi);
            let combined_area = aabb_surface_area(comb_lo, comb_hi);
            let cost = 2.0 * combined_area;
            let inherit_cost = 2.0 * (combined_area - area);

            let child_cost = |child: u32| -> f32 {
                let c = self.nodes[child as usize];
                let (ulo, uhi) = aabb_union(leaf_lo, leaf_hi, c.lo, c.hi);
                if c.is_leaf() {
                    aabb_surface_area(ulo, uhi) + inherit_cost
                } else {
                    (aabb_surface_area(ulo, uhi)
                        - aabb_surface_area(c.lo, c.hi))
                        + inherit_cost
                }
            };
            let cost_left = child_cost(n.left);
            let cost_right = child_cost(n.right);
            if cost < cost_left && cost < cost_right {
                break;
            }
            index = if cost_left < cost_right {
                n.left
            } else {
                n.right
            };
        }

        let sibling = index;
        let old_parent = self.nodes[sibling as usize].parent;
        let (new_lo, new_hi) = aabb_union(
            leaf_lo,
            leaf_hi,
            self.nodes[sibling as usize].lo,
            self.nodes[sibling as usize].hi,
        );
        let new_parent = self.alloc_node(BvhNode {
            lo: new_lo,
            hi: new_hi,
            parent: old_parent,
            left: sibling,
            right: leaf,
            height: self.nodes[sibling as usize].height + 1,
        });
        if old_parent != NONE {
            if self.nodes[old_parent as usize].left == sibling {
                self.nodes[old_parent as usize].left = new_parent;
            } else {
                self.nodes[old_parent as usize].right = new_parent;
            }
        } else {
            self.root = new_parent;
        }
        self.nodes[sibling as usize].parent = new_parent;
        self.nodes[leaf as usize].parent = new_parent;

        self.fix_upwards(self.nodes[leaf as usize].parent);
    }

    fn remove_leaf(&mut self, leaf: u32) {
        if leaf == self.root {
            self.root = NONE;
            return;
        }
        let parent = self.nodes[leaf as usize].parent;
        let grand_parent = self.nodes[parent as usize].parent;
        let sibling = if self.nodes[parent as usize].left == leaf {
            self.nodes[parent as usize].right
        } else {
            self.nodes[parent as usize].left
        };

        if grand_parent != NONE {
            if self.nodes[grand_parent as usize].left == parent {
                self.nodes[grand_parent as usize].left = sibling;
            } else {
                self.nodes[grand_parent as usize].right = sibling;
            }
            self.nodes[sibling as usize].parent = grand_parent;
            self.free_list.push(parent);
            self.fix_upwards(grand_parent);
        } else {
            self.root = sibling;
            self.nodes[sibling as usize].parent = NONE;
            self.free_list.push(parent);
        }
    }

    fn fix_upwards(&mut self, mut index: u32) {
        while index != NONE {
            index = self.balance(index);
            let left = self.nodes[index as usize].left;
            let right = self.nodes[index as usize].right;
            let (lo, hi) = aabb_union(
                self.nodes[left as usize].lo,
                self.nodes[left as usize].hi,
                self.nodes[right as usize].lo,
                self.nodes[right as usize].hi,
            );
            let height = 1 + self.nodes[left as usize]
                .height
                .max(self.nodes[right as usize].height);
            let n = &mut self.nodes[index as usize];
            n.lo = lo;
            n.hi = hi;
            n.height = height;
            index = n.parent;
        }
    }

    fn balance(&mut self, i_a: u32) -> u32 {
        let a = self.nodes[i_a as usize];
        if a.is_leaf() || a.height < 2 {
            return i_a;
        }
        let i_b = a.left;
        let i_c = a.right;
        let balance =
            self.nodes[i_c as usize].height - self.nodes[i_b as usize].height;

        if balance > 1 {
            let i_f = self.nodes[i_c as usize].left;
            let i_g = self.nodes[i_c as usize].right;
            self.nodes[i_c as usize].left = i_a;
            self.nodes[i_c as usize].parent = a.parent;
            self.nodes[i_a as usize].parent = i_c;
            if a.parent != NONE {
                if self.nodes[a.parent as usize].left == i_a {
                    self.nodes[a.parent as usize].left = i_c;
                } else {
                    self.nodes[a.parent as usize].right = i_c;
                }
            } else {
                self.root = i_c;
            }
            if self.nodes[i_f as usize].height > self.nodes[i_g as usize].height
            {
                self.nodes[i_c as usize].right = i_f;
                self.nodes[i_a as usize].right = i_g;
                self.nodes[i_g as usize].parent = i_a;
                self.refit(i_a, i_b, i_g);
                self.refit(i_c, i_a, i_f);
            } else {
                self.nodes[i_c as usize].right = i_g;
                self.nodes[i_a as usize].right = i_f;
                self.nodes[i_f as usize].parent = i_a;
                self.refit(i_a, i_b, i_f);
                self.refit(i_c, i_a, i_g);
            }
            return i_c;
        }

        if balance < -1 {
            let i_d = self.nodes[i_b as usize].left;
            let i_e = self.nodes[i_b as usize].right;
            self.nodes[i_b as usize].left = i_a;
            self.nodes[i_b as usize].parent = a.parent;
            self.nodes[i_a as usize].parent = i_b;
            if a.parent != NONE {
                if self.nodes[a.parent as usize].left == i_a {
                    self.nodes[a.parent as usize].left = i_b;
                } else {
                    self.nodes[a.parent as usize].right = i_b;
                }
            } else {
                self.root = i_b;
            }
            if self.nodes[i_d as usize].height > self.nodes[i_e as usize].height
            {
                self.nodes[i_b as usize].right = i_d;
                self.nodes[i_a as usize].left = i_e;
                self.nodes[i_e as usize].parent = i_a;
                self.refit(i_a, i_c, i_e);
                self.refit(i_b, i_a, i_d);
            } else {
                self.nodes[i_b as usize].right = i_e;
                self.nodes[i_a as usize].left = i_d;
                self.nodes[i_d as usize].parent = i_a;
                self.refit(i_a, i_c, i_d);
                self.refit(i_b, i_a, i_e);
            }
            return i_b;
        }
        i_a
    }

    #[inline]
    fn refit(&mut self, parent: u32, child0: u32, child1: u32) {
        let (lo, hi) = aabb_union(
            self.nodes[child0 as usize].lo,
            self.nodes[child0 as usize].hi,
            self.nodes[child1 as usize].lo,
            self.nodes[child1 as usize].hi,
        );
        let h = 1 + self.nodes[child0 as usize]
            .height
            .max(self.nodes[child1 as usize].height);
        let n = &mut self.nodes[parent as usize];
        n.lo = lo;
        n.hi = hi;
        n.height = h;
    }

    /// Queries every leaf overlapping `(lo, hi)` and short-circuits as soon as
    /// `visitor(tri_id)` returns `true`.
    pub(crate) fn query_any<F: FnMut(u32) -> bool>(
        &self,
        lo: [f32; 3],
        hi: [f32; 3],
        stack: &mut Vec<u32>,
        mut visitor: F,
    ) -> bool {
        if self.root == NONE {
            return false;
        }
        stack.clear();
        stack.push(self.root);
        while let Some(idx) = stack.pop() {
            let n = &self.nodes[idx as usize];
            if !aabb_overlaps(n.lo, n.hi, lo, hi) {
                continue;
            }
            if n.is_leaf() {
                if visitor(n.left) {
                    return true;
                }
            } else {
                stack.push(n.left);
                stack.push(n.right);
            }
        }
        false
    }
}
