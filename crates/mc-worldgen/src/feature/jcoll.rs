//! Emulation of `java.util.HashSet<BlockPos>` iteration order. Vanilla features iterate hash
//! sets of positions, which decides the order of random draws and block writes.
//!
//! Reproduces `java.util.HashMap` (JDK 25) exactly: `hash ^ (hash >>> 16)` spreading,
//! power-of-two tables starting at 16, resize at 0.75 load with order-preserving lo/hi splits,
//! appends at the chain tail, and the red-black "tree bins" (a chain reaching 9 nodes is
//! treeified in tables of 64+, otherwise the table grows). Tree bins change iteration order:
//! the root is moved to the front of the bin and new nodes are linked right after their tree
//! parent; resizes split trees and untreeify halves of 6 or fewer nodes; iterator removal does
//! not move the root (`movable = false`), `remove` does.
//!
//! The only non-reproducible case is vanilla's own: two different positions with the *same* full
//! hash in one tree bin are ordered by `System.identityHashCode`. Such tie-breaks are counted in
//! `tie_breaks` (this port orders them as "left").

/// vanilla `Vec3i.hashCode`: `(y + z * 31) * 31 + x` (int arithmetic).
#[inline]
pub fn block_pos_hash(x: i32, y: i32, z: i32) -> i32 {
    y.wrapping_add(z.wrapping_mul(31)).wrapping_mul(31).wrapping_add(x)
}

#[inline]
fn spread(h: i32) -> i32 {
    h ^ ((h as u32) >> 16) as i32
}

type Pos = (i32, i32, i32);
const NIL: u32 = u32::MAX;

#[derive(Clone, Debug)]
struct Node {
    key: Pos,
    hash: i32,
    next: u32,
    // tree-bin fields (valid while `tree`)
    tree: bool,
    parent: u32,
    left: u32,
    right: u32,
    prev: u32,
    red: bool,
}

#[derive(Clone, Debug, Default)]
pub struct JavaPosSet {
    nodes: Vec<Node>,
    table: Vec<u32>,
    size: usize,
    /// Lower bound of the first non-empty bucket (speeds up `pop_first`).
    first: usize,
    /// Number of `treeifyBin` conversions (diagnostics).
    pub tree_bins: u32,
    /// Equal-hash tie-breaks inside tree bins (identity-hash order in vanilla).
    pub tie_breaks: u32,
}

impl JavaPosSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    #[inline]
    fn idx(&self, h: i32) -> usize {
        (h as u32 as usize) & (self.table.len() - 1)
    }

    fn new_node(&mut self, key: Pos, hash: i32, next: u32, tree: bool) -> u32 {
        self.nodes.push(Node { key, hash, next, tree, parent: NIL, left: NIL, right: NIL, prev: NIL, red: false });
        (self.nodes.len() - 1) as u32
    }

    // ------------------------------------------------------------------ lookup

    fn find(&self, mut p: u32, h: i32, k: Pos) -> u32 {
        while p != NIL {
            let n = &self.nodes[p as usize];
            let (pl, pr) = (n.left, n.right);
            if n.hash > h {
                p = pl;
            } else if n.hash < h {
                p = pr;
            } else if n.key == k {
                return p;
            } else if pl == NIL {
                p = pr;
            } else if pr == NIL {
                p = pl;
            } else {
                let q = self.find(pr, h, k);
                if q != NIL {
                    return q;
                }
                p = pl;
            }
        }
        NIL
    }

    fn root_of(&self, mut r: u32) -> u32 {
        loop {
            let p = self.nodes[r as usize].parent;
            if p == NIL {
                return r;
            }
            r = p;
        }
    }

    fn get_node(&self, k: Pos) -> u32 {
        if self.table.is_empty() {
            return NIL;
        }
        let h = spread(block_pos_hash(k.0, k.1, k.2));
        let first = self.table[self.idx(h)];
        if first == NIL {
            return NIL;
        }
        let f = &self.nodes[first as usize];
        if f.hash == h && f.key == k {
            return first;
        }
        if f.tree {
            let root = if f.parent != NIL { self.root_of(first) } else { first };
            return self.find(root, h, k);
        }
        let mut e = f.next;
        while e != NIL {
            let n = &self.nodes[e as usize];
            if n.hash == h && n.key == k {
                return e;
            }
            e = n.next;
        }
        NIL
    }

    pub fn contains(&self, p: Pos) -> bool {
        self.get_node(p) != NIL
    }

    // ------------------------------------------------------------------ red-black tree

    fn rotate_left(&mut self, mut root: u32, p: u32) -> u32 {
        if p == NIL {
            return root;
        }
        let r = self.nodes[p as usize].right;
        if r == NIL {
            return root;
        }
        let rl = self.nodes[r as usize].left;
        self.nodes[p as usize].right = rl;
        if rl != NIL {
            self.nodes[rl as usize].parent = p;
        }
        let pp = self.nodes[p as usize].parent;
        self.nodes[r as usize].parent = pp;
        if pp == NIL {
            root = r;
            self.nodes[r as usize].red = false;
        } else if self.nodes[pp as usize].left == p {
            self.nodes[pp as usize].left = r;
        } else {
            self.nodes[pp as usize].right = r;
        }
        self.nodes[r as usize].left = p;
        self.nodes[p as usize].parent = r;
        root
    }

    fn rotate_right(&mut self, mut root: u32, p: u32) -> u32 {
        if p == NIL {
            return root;
        }
        let l = self.nodes[p as usize].left;
        if l == NIL {
            return root;
        }
        let lr = self.nodes[l as usize].right;
        self.nodes[p as usize].left = lr;
        if lr != NIL {
            self.nodes[lr as usize].parent = p;
        }
        let pp = self.nodes[p as usize].parent;
        self.nodes[l as usize].parent = pp;
        if pp == NIL {
            root = l;
            self.nodes[l as usize].red = false;
        } else if self.nodes[pp as usize].right == p {
            self.nodes[pp as usize].right = l;
        } else {
            self.nodes[pp as usize].left = l;
        }
        self.nodes[l as usize].right = p;
        self.nodes[p as usize].parent = l;
        root
    }

    fn red(&self, n: u32) -> bool {
        n != NIL && self.nodes[n as usize].red
    }

    fn parent(&self, n: u32) -> u32 {
        if n == NIL { NIL } else { self.nodes[n as usize].parent }
    }

    fn balance_insertion(&mut self, mut root: u32, mut x: u32) -> u32 {
        self.nodes[x as usize].red = true;
        loop {
            let mut xp = self.nodes[x as usize].parent;
            if xp == NIL {
                self.nodes[x as usize].red = false;
                return x;
            }
            if !self.nodes[xp as usize].red {
                return root;
            }
            let mut xpp = self.nodes[xp as usize].parent;
            if xpp == NIL {
                return root;
            }
            let xppl = self.nodes[xpp as usize].left;
            if xp == xppl {
                let xppr = self.nodes[xpp as usize].right;
                if self.red(xppr) {
                    self.nodes[xppr as usize].red = false;
                    self.nodes[xp as usize].red = false;
                    self.nodes[xpp as usize].red = true;
                    x = xpp;
                } else {
                    if x == self.nodes[xp as usize].right {
                        x = xp;
                        root = self.rotate_left(root, x);
                        xp = self.nodes[x as usize].parent;
                        xpp = self.parent(xp);
                    }
                    if xp != NIL {
                        self.nodes[xp as usize].red = false;
                        if xpp != NIL {
                            self.nodes[xpp as usize].red = true;
                            root = self.rotate_right(root, xpp);
                        }
                    }
                }
            } else if self.red(xppl) {
                self.nodes[xppl as usize].red = false;
                self.nodes[xp as usize].red = false;
                self.nodes[xpp as usize].red = true;
                x = xpp;
            } else {
                if x == self.nodes[xp as usize].left {
                    x = xp;
                    root = self.rotate_right(root, x);
                    xp = self.nodes[x as usize].parent;
                    xpp = self.parent(xp);
                }
                if xp != NIL {
                    self.nodes[xp as usize].red = false;
                    if xpp != NIL {
                        self.nodes[xpp as usize].red = true;
                        root = self.rotate_left(root, xpp);
                    }
                }
            }
        }
    }

    fn balance_deletion(&mut self, mut root: u32, mut x: u32) -> u32 {
        while x != NIL && x != root {
            let mut xp = self.nodes[x as usize].parent;
            if xp == NIL {
                self.nodes[x as usize].red = false;
                return x;
            }
            if self.nodes[x as usize].red {
                self.nodes[x as usize].red = false;
                return root;
            }
            let mut xpl = self.nodes[xp as usize].left;
            if xpl == x {
                let mut xpr = self.nodes[xp as usize].right;
                if self.red(xpr) {
                    self.nodes[xpr as usize].red = false;
                    self.nodes[xp as usize].red = true;
                    root = self.rotate_left(root, xp);
                    xp = self.nodes[x as usize].parent;
                    xpr = if xp == NIL { NIL } else { self.nodes[xp as usize].right };
                }
                if xpr == NIL {
                    x = xp;
                } else {
                    let sl = self.nodes[xpr as usize].left;
                    let mut sr = self.nodes[xpr as usize].right;
                    if self.red(sr) || self.red(sl) {
                        if !self.red(sr) {
                            if sl != NIL {
                                self.nodes[sl as usize].red = false;
                            }
                            self.nodes[xpr as usize].red = true;
                            root = self.rotate_right(root, xpr);
                            xp = self.nodes[x as usize].parent;
                            xpr = if xp == NIL { NIL } else { self.nodes[xp as usize].right };
                        }
                        if xpr != NIL {
                            self.nodes[xpr as usize].red = if xp == NIL { false } else { self.nodes[xp as usize].red };
                            sr = self.nodes[xpr as usize].right;
                            if sr != NIL {
                                self.nodes[sr as usize].red = false;
                            }
                        }
                        if xp != NIL {
                            self.nodes[xp as usize].red = false;
                            root = self.rotate_left(root, xp);
                        }
                        x = root;
                    } else {
                        self.nodes[xpr as usize].red = true;
                        x = xp;
                    }
                }
            } else {
                if self.red(xpl) {
                    self.nodes[xpl as usize].red = false;
                    self.nodes[xp as usize].red = true;
                    root = self.rotate_right(root, xp);
                    xp = self.nodes[x as usize].parent;
                    xpl = if xp == NIL { NIL } else { self.nodes[xp as usize].left };
                }
                if xpl == NIL {
                    x = xp;
                } else {
                    let mut sl = self.nodes[xpl as usize].left;
                    let sr = self.nodes[xpl as usize].right;
                    if self.red(sl) || self.red(sr) {
                        if !self.red(sl) {
                            if sr != NIL {
                                self.nodes[sr as usize].red = false;
                            }
                            self.nodes[xpl as usize].red = true;
                            root = self.rotate_left(root, xpl);
                            xp = self.nodes[x as usize].parent;
                            xpl = if xp == NIL { NIL } else { self.nodes[xp as usize].left };
                        }
                        if xpl != NIL {
                            self.nodes[xpl as usize].red = if xp == NIL { false } else { self.nodes[xp as usize].red };
                            sl = self.nodes[xpl as usize].left;
                            if sl != NIL {
                                self.nodes[sl as usize].red = false;
                            }
                        }
                        if xp != NIL {
                            self.nodes[xp as usize].red = false;
                            root = self.rotate_right(root, xp);
                        }
                        x = root;
                    } else {
                        self.nodes[xpl as usize].red = true;
                        x = xp;
                    }
                }
            }
        }
        root
    }

    fn move_root_to_front(&mut self, root: u32) {
        if root == NIL || self.table.is_empty() {
            return;
        }
        let index = self.idx(self.nodes[root as usize].hash);
        let first = self.table[index];
        if root != first {
            self.table[index] = root;
            self.first = self.first.min(index);
            let rp = self.nodes[root as usize].prev;
            let rn = self.nodes[root as usize].next;
            if rn != NIL {
                self.nodes[rn as usize].prev = rp;
            }
            if rp != NIL {
                self.nodes[rp as usize].next = rn;
            }
            if first != NIL {
                self.nodes[first as usize].prev = root;
            }
            self.nodes[root as usize].next = first;
            self.nodes[root as usize].prev = NIL;
        }
    }

    /// `TreeNode.treeify`: build the tree over the bin list starting at `head`.
    fn treeify(&mut self, head: u32) {
        let mut root = NIL;
        let mut x = head;
        while x != NIL {
            let next = self.nodes[x as usize].next;
            self.nodes[x as usize].left = NIL;
            self.nodes[x as usize].right = NIL;
            if root == NIL {
                self.nodes[x as usize].parent = NIL;
                self.nodes[x as usize].red = false;
                root = x;
            } else {
                let h = self.nodes[x as usize].hash;
                let mut p = root;
                let (mut dir, mut xp);
                loop {
                    let ph = self.nodes[p as usize].hash;
                    dir = if ph > h {
                        -1
                    } else if ph < h {
                        1
                    } else {
                        self.tie_breaks += 1;
                        -1
                    };
                    xp = p;
                    p = if dir <= 0 { self.nodes[p as usize].left } else { self.nodes[p as usize].right };
                    if p == NIL {
                        break;
                    }
                }
                self.nodes[x as usize].parent = xp;
                if dir <= 0 {
                    self.nodes[xp as usize].left = x;
                } else {
                    self.nodes[xp as usize].right = x;
                }
                root = self.balance_insertion(root, x);
            }
            x = next;
        }
        self.move_root_to_front(root);
    }

    /// `TreeNode.untreeify`: plain nodes in the same `next` order.
    fn untreeify(&mut self, head: u32) -> u32 {
        let mut q = head;
        while q != NIL {
            let n = &mut self.nodes[q as usize];
            n.tree = false;
            n.parent = NIL;
            n.left = NIL;
            n.right = NIL;
            n.prev = NIL;
            q = n.next;
        }
        head
    }

    fn treeify_bin(&mut self, h: i32) {
        if self.table.len() < 64 {
            self.resize();
            return;
        }
        let index = self.idx(h);
        let mut e = self.table[index];
        if e == NIL {
            return;
        }
        self.tree_bins += 1;
        let head = e;
        let mut tl = NIL;
        while e != NIL {
            let n = &mut self.nodes[e as usize];
            n.tree = true;
            n.prev = tl;
            tl = e;
            e = n.next;
        }
        self.treeify(head);
    }

    /// `TreeNode.putTreeVal`; returns false when the key is already present.
    fn put_tree_val(&mut self, first: u32, h: i32, k: Pos) -> bool {
        let root = if self.nodes[first as usize].parent != NIL { self.root_of(first) } else { first };
        let mut searched = false;
        let mut p = root;
        let (mut dir, mut xp);
        loop {
            let ph = self.nodes[p as usize].hash;
            if ph > h {
                dir = -1;
            } else if ph < h {
                dir = 1;
            } else {
                if self.nodes[p as usize].key == k {
                    return false;
                }
                if !searched {
                    searched = true;
                    let (l, r) = (self.nodes[p as usize].left, self.nodes[p as usize].right);
                    if (l != NIL && self.find(l, h, k) != NIL) || (r != NIL && self.find(r, h, k) != NIL) {
                        return false;
                    }
                }
                self.tie_breaks += 1;
                dir = -1;
            }
            xp = p;
            p = if dir <= 0 { self.nodes[p as usize].left } else { self.nodes[p as usize].right };
            if p == NIL {
                break;
            }
        }
        let xpn = self.nodes[xp as usize].next;
        let x = self.new_node(k, h, xpn, true);
        if dir <= 0 {
            self.nodes[xp as usize].left = x;
        } else {
            self.nodes[xp as usize].right = x;
        }
        self.nodes[xp as usize].next = x;
        self.nodes[x as usize].parent = xp;
        self.nodes[x as usize].prev = xp;
        if xpn != NIL {
            self.nodes[xpn as usize].prev = x;
        }
        let r = self.balance_insertion(root, x);
        self.move_root_to_front(r);
        true
    }

    /// `HashMap.resize`.
    fn resize(&mut self) {
        let old_cap = self.table.len();
        let new_cap = if old_cap == 0 { 16 } else { old_cap * 2 };
        let old = std::mem::replace(&mut self.table, vec![NIL; new_cap]);
        self.first = 0;
        for (j, &head) in old.iter().enumerate() {
            if head == NIL {
                continue;
            }
            let e = &self.nodes[head as usize];
            if e.next == NIL {
                let i = self.idx(e.hash);
                self.table[i] = head;
            } else if e.tree {
                self.split(head, j, old_cap);
            } else {
                let (mut lo_h, mut lo_t, mut hi_h, mut hi_t) = (NIL, NIL, NIL, NIL);
                let mut e = head;
                while e != NIL {
                    let next = self.nodes[e as usize].next;
                    if (self.nodes[e as usize].hash as u32 as usize) & old_cap == 0 {
                        if lo_t == NIL {
                            lo_h = e;
                        } else {
                            self.nodes[lo_t as usize].next = e;
                        }
                        lo_t = e;
                    } else {
                        if hi_t == NIL {
                            hi_h = e;
                        } else {
                            self.nodes[hi_t as usize].next = e;
                        }
                        hi_t = e;
                    }
                    e = next;
                }
                if lo_t != NIL {
                    self.nodes[lo_t as usize].next = NIL;
                    self.table[j] = lo_h;
                }
                if hi_t != NIL {
                    self.nodes[hi_t as usize].next = NIL;
                    self.table[j + old_cap] = hi_h;
                }
            }
        }
    }

    /// `TreeNode.split` during a resize.
    fn split(&mut self, head: u32, index: usize, bit: usize) {
        let (mut lo_h, mut lo_t, mut hi_h, mut hi_t) = (NIL, NIL, NIL, NIL);
        let (mut lc, mut hc) = (0, 0);
        let mut e = head;
        while e != NIL {
            let next = self.nodes[e as usize].next;
            self.nodes[e as usize].next = NIL;
            if (self.nodes[e as usize].hash as u32 as usize) & bit == 0 {
                self.nodes[e as usize].prev = lo_t;
                if lo_t == NIL {
                    lo_h = e;
                } else {
                    self.nodes[lo_t as usize].next = e;
                }
                lo_t = e;
                lc += 1;
            } else {
                self.nodes[e as usize].prev = hi_t;
                if hi_t == NIL {
                    hi_h = e;
                } else {
                    self.nodes[hi_t as usize].next = e;
                }
                hi_t = e;
                hc += 1;
            }
            e = next;
        }
        if lo_h != NIL {
            if lc <= 6 {
                self.table[index] = self.untreeify(lo_h);
            } else {
                self.table[index] = lo_h;
                if hi_h != NIL {
                    self.treeify(lo_h);
                }
            }
        }
        if hi_h != NIL {
            if hc <= 6 {
                self.table[index + bit] = self.untreeify(hi_h);
            } else {
                self.table[index + bit] = hi_h;
                if lo_h != NIL {
                    self.treeify(hi_h);
                }
            }
        }
    }

    /// `HashSet.add`; returns false when already present.
    pub fn insert(&mut self, p: Pos) -> bool {
        if self.table.is_empty() {
            self.resize();
        }
        let h = spread(block_pos_hash(p.0, p.1, p.2));
        let i = self.idx(h);
        let first = self.table[i];
        if first == NIL {
            let n = self.new_node(p, h, NIL, false);
            self.table[i] = n;
            self.first = self.first.min(i);
        } else {
            let f = &self.nodes[first as usize];
            if f.hash == h && f.key == p {
                return false;
            }
            if f.tree {
                if !self.put_tree_val(first, h, p) {
                    return false;
                }
            } else {
                let mut q = first;
                let mut bin_count = 0;
                loop {
                    let e = self.nodes[q as usize].next;
                    if e == NIL {
                        let n = self.new_node(p, h, NIL, false);
                        self.nodes[q as usize].next = n;
                        if bin_count >= 7 {
                            self.treeify_bin(h);
                        }
                        break;
                    }
                    let en = &self.nodes[e as usize];
                    if en.hash == h && en.key == p {
                        return false;
                    }
                    q = e;
                    bin_count += 1;
                }
            }
        }
        self.size += 1;
        if self.size > self.table.len() * 3 / 4 {
            self.resize();
        }
        true
    }

    /// `TreeNode.removeTreeNode(map, tab, movable)`.
    fn remove_tree_node(&mut self, this: u32, movable: bool) {
        let index = self.idx(self.nodes[this as usize].hash);
        let mut first = self.table[index];
        let mut root = first;
        let succ = self.nodes[this as usize].next;
        let pred = self.nodes[this as usize].prev;
        if pred == NIL {
            first = succ;
            self.table[index] = succ;
        } else {
            self.nodes[pred as usize].next = succ;
        }
        if succ != NIL {
            self.nodes[succ as usize].prev = pred;
        }
        if first == NIL {
            return;
        }
        if self.nodes[root as usize].parent != NIL {
            root = self.root_of(root);
        }
        let too_small = movable && {
            let rn = &self.nodes[root as usize];
            rn.right == NIL || rn.left == NIL || self.nodes[rn.left as usize].left == NIL
        };
        if too_small {
            self.table[index] = self.untreeify(first);
            return;
        }
        let pl = self.nodes[this as usize].left;
        let pr = self.nodes[this as usize].right;
        let replacement = if pl != NIL && pr != NIL {
            let mut s = pr;
            while self.nodes[s as usize].left != NIL {
                s = self.nodes[s as usize].left;
            }
            let c = self.nodes[s as usize].red;
            self.nodes[s as usize].red = self.nodes[this as usize].red;
            self.nodes[this as usize].red = c;
            let sr = self.nodes[s as usize].right;
            let pp = self.nodes[this as usize].parent;
            if s == pr {
                self.nodes[this as usize].parent = s;
                self.nodes[s as usize].right = this;
            } else {
                let sp = self.nodes[s as usize].parent;
                self.nodes[this as usize].parent = sp;
                if sp != NIL {
                    if s == self.nodes[sp as usize].left {
                        self.nodes[sp as usize].left = this;
                    } else {
                        self.nodes[sp as usize].right = this;
                    }
                }
                self.nodes[s as usize].right = pr;
                if pr != NIL {
                    self.nodes[pr as usize].parent = s;
                }
            }
            self.nodes[this as usize].left = NIL;
            self.nodes[this as usize].right = sr;
            if sr != NIL {
                self.nodes[sr as usize].parent = this;
            }
            self.nodes[s as usize].left = pl;
            if pl != NIL {
                self.nodes[pl as usize].parent = s;
            }
            self.nodes[s as usize].parent = pp;
            if pp == NIL {
                root = s;
            } else if this == self.nodes[pp as usize].left {
                self.nodes[pp as usize].left = s;
            } else {
                self.nodes[pp as usize].right = s;
            }
            if sr != NIL { sr } else { this }
        } else if pl != NIL {
            pl
        } else if pr != NIL {
            pr
        } else {
            this
        };
        if replacement != this {
            let pp = self.nodes[this as usize].parent;
            self.nodes[replacement as usize].parent = pp;
            if pp == NIL {
                root = replacement;
                self.nodes[replacement as usize].red = false;
            } else if this == self.nodes[pp as usize].left {
                self.nodes[pp as usize].left = replacement;
            } else {
                self.nodes[pp as usize].right = replacement;
            }
            let n = &mut self.nodes[this as usize];
            n.left = NIL;
            n.right = NIL;
            n.parent = NIL;
        }
        let r = if self.nodes[this as usize].red { root } else { self.balance_deletion(root, replacement) };
        if replacement == this {
            let pp = self.nodes[this as usize].parent;
            self.nodes[this as usize].parent = NIL;
            if pp != NIL {
                if this == self.nodes[pp as usize].left {
                    self.nodes[pp as usize].left = NIL;
                } else if this == self.nodes[pp as usize].right {
                    self.nodes[pp as usize].right = NIL;
                }
            }
        }
        if movable {
            self.move_root_to_front(r);
        }
    }

    /// `HashMap.removeNode(hash, key, null, false, movable)`.
    fn remove_node(&mut self, p: Pos, movable: bool) -> bool {
        if self.table.is_empty() {
            return false;
        }
        let node = self.get_node(p);
        if node == NIL {
            return false;
        }
        let index = self.idx(self.nodes[node as usize].hash);
        let first = self.table[index];
        if self.nodes[node as usize].tree {
            self.remove_tree_node(node, movable);
        } else if node == first {
            self.table[index] = self.nodes[node as usize].next;
        } else {
            let mut q = first;
            while self.nodes[q as usize].next != node {
                q = self.nodes[q as usize].next;
            }
            self.nodes[q as usize].next = self.nodes[node as usize].next;
        }
        self.size -= 1;
        true
    }

    /// `HashSet.remove`.
    pub fn remove(&mut self, p: Pos) -> bool {
        self.remove_node(p, true)
    }

    /// `Iterator it = set.iterator(); p = it.next(); it.remove();` (first element in iteration order).
    pub fn pop_first(&mut self) -> Option<Pos> {
        if self.size == 0 {
            return None;
        }
        let mut i = self.first;
        while self.table[i] == NIL {
            i += 1;
        }
        self.first = i;
        let key = self.nodes[self.table[i] as usize].key;
        self.remove_node(key, false);
        Some(key)
    }

    /// Iteration order of `HashSet.iterator()`.
    pub fn iter(&self) -> impl Iterator<Item = Pos> + '_ {
        self.table.iter().flat_map(move |&head| {
            let mut e = head;
            std::iter::from_fn(move || {
                if e == NIL {
                    return None;
                }
                let n = &self.nodes[e as usize];
                e = n.next;
                Some(n.key)
            })
        })
    }

    pub fn to_vec(&self) -> Vec<Pos> {
        self.iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_order_follows_buckets_and_pop_matches_iteration() {
        let mut s = JavaPosSet::new();
        for p in [(0, 0, 0), (1, 0, 0), (0, 0, 1), (16, 0, 0), (-1, 5, 3)] {
            s.insert(p);
        }
        let hashes: Vec<usize> = s.iter().map(|p| (spread(block_pos_hash(p.0, p.1, p.2)) as u32 as usize) & 15).collect();
        let mut sorted = hashes.clone();
        sorted.sort();
        assert_eq!(hashes, sorted);
        assert_eq!(s.len(), 5);
        assert!(!s.insert((1, 0, 0)));
        let order = s.to_vec();
        let mut popped = Vec::new();
        while let Some(p) = s.pop_first() {
            popped.push(p);
        }
        assert_eq!(order, popped);
        assert!(s.is_empty());
    }

    fn dump(name: &str, s: &JavaPosSet) -> String {
        let mut out = format!("{name}:");
        for p in s.iter() {
            out.push_str(&format!(" {},{},{}", p.0, p.1, p.2));
        }
        out
    }

    /// Same operation sequence as `oracle/HashSetRef.java`; expected orders recorded from
    /// `java.util.HashSet` (JDK 25), including treeified bins, splits and removals.
    #[test]
    fn matches_java_hashset_reference() {
        let reference: Vec<&str> = include_str!("testdata/hashset_ref.txt").lines().collect();
        let mut got = Vec::new();
        let mut s = JavaPosSet::new();
        for y in 0..4 {
            for i in 0..20 {
                s.insert((i, y, -i));
            }
        }
        got.push(dump("A", &s));
        for _ in 0..10 {
            s.pop_first();
        }
        got.push(dump("B", &s));
        for i in 0..30 {
            s.insert((i * 7 - 50, 5, 3 - i * 7));
        }
        got.push(dump("C", &s));
        for y in 0..4 {
            for i in (0..20).step_by(3) {
                s.remove((i, y, -i));
            }
        }
        got.push(dump("D", &s));
        let mut t = JavaPosSet::new();
        for x in -7..=7 {
            for z in -7..=7 {
                t.insert((x + 1000, 70 + ((x * z) & 3), z - 2000));
            }
        }
        got.push(dump("E", &t));
        while t.len() > 100 {
            t.pop_first();
        }
        for x in 0..40 {
            t.insert((x, 64, -x));
        }
        got.push(dump("F", &t));
        assert!(s.tree_bins > 0, "scenario must exercise tree bins");
        for (g, r) in got.iter().zip(reference.iter()) {
            assert_eq!(g, r);
        }
        assert_eq!(got.len(), reference.len());
    }

    #[test]
    fn tree_bins_keep_set_semantics() {
        let mut s = JavaPosSet::new();
        let mut all = Vec::new();
        for x in -3..=3 {
            for z in -3..=3 {
                for y in [10, 11] {
                    s.insert((x, y, z));
                    all.push((x, y, z));
                }
            }
        }
        assert_eq!(s.len(), all.len());
        for p in &all {
            assert!(s.contains(*p));
        }
        let mut it = s.to_vec();
        it.sort();
        all.sort();
        assert_eq!(it, all);
        for p in all.iter().step_by(3) {
            assert!(s.remove(*p));
        }
        for (i, p) in all.iter().enumerate() {
            assert_eq!(s.contains(*p), i % 3 != 0);
        }
        assert_eq!(s.to_vec().len(), s.len());
    }
}
