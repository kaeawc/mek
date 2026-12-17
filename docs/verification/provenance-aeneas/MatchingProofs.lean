import Matching
open Aeneas Aeneas.Std Result ControlFlow

namespace matching

/-- `getElem!` with the default of `Option`: out of range is `none`. -/
theorem allNone_append {α} (l : List (Option α)) (h : ∀ j : Nat, l[j]! = none) :
    ∀ j : Nat, (l ++ [none])[j]! = none := by
  intro j
  simp only [List.getElem!_eq_getElem?_getD] at h ⊢
  rw [List.getElem?_append]
  split
  · exact h j
  · cases hj : j - l.length
    · simp
    · simp; rfl

/-- The push loop: `out` grows to `b`'s length, every entry `none`. -/
theorem matches_loop0_spec (b : Slice Std.U32) (out : alloc.vec.Vec (Option Std.Usize))
    (h : out.length ≤ b.length) (hn : ∀ j : Nat, out.val[j]! = none) :
    matches_loop0 b out ⦃ r => r.length = b.length ∧ ∀ j : Nat, r.val[j]! = none ⦄ := by
  unfold matches_loop0
  apply loop.spec_decr_nat (fun o => b.length - o.length)
    (fun o => o.length ≤ b.length ∧ ∀ j : Nat, o.val[j]! = none)
  · rintro o ⟨h1, h2⟩
    unfold matches_loop0.body
    step*
    · have := allNone_append o.val h2
      rw [← out1_post] at this
      have hl : out1.val.length = o.val.length + 1 := by simp [out1_post]
      have hlt : o.val.length < b.val.length := by scalar_tac
      split_conjs
      · simp only [alloc.vec.Vec.length, Slice.length]; agrind
      · exact this
      · simp only [alloc.vec.Vec.length, Slice.length]; agrind
  · exact ⟨h, hn⟩

/-- Each match is between equal ids, inside both slices. -/
def Sound (a b : Slice Std.U32) (out : List (Option Std.Usize)) : Prop :=
  ∀ (j : Nat) (i : Std.Usize), out[j]! = some i →
    i.val < a.length ∧ j < b.length ∧ a.val[i.val]! = b.val[j]!

/-- The matched indices increase: no line of `a` is matched twice, and matches never cross. -/
def Mono (out : List (Option Std.Usize)) : Prop :=
  ∀ (j1 j2 : Nat) (i1 i2 : Std.Usize), j1 < j2 → out[j1]! = some i1 → out[j2]! = some i2 →
    i1.val < i2.val

theorem getElem!_set_opt {α} (l : List (Option α)) (k j : Nat) (v : Option α) (hk : k < l.length) :
    (l.set k v)[j]! = if j = k then v else l[j]! := by
  simp only [List.getElem!_eq_getElem?_getD, List.getElem?_set]
  by_cases h : j = k
  · subst h; simp [hk]
  · simp [Ne.symm h, h]

theorem sound_set (a b : Slice Std.U32) (o : List (Option Std.Usize)) (k : Nat) (i : Std.Usize)
    (hs : Sound a b o) (hk : k < o.length) (hkb : k < b.length) (hi : i.val < a.length)
    (heq : a.val[i.val]! = b.val[k]!) : Sound a b (o.set k (some i)) := by
  intro j i' h
  rw [getElem!_set_opt o k j _ hk] at h
  by_cases hj : j = k
  · subst hj; rw [ite_eq_left rfl] at h; cases h; exact ⟨hi, hkb, heq⟩
  · rw [ite_eq_right hj] at h; exact hs j i' h

theorem mono_set (o : List (Option Std.Usize)) (k : Nat) (i : Std.Usize)
    (hm : Mono o) (hk : k < o.length)
    (hlo : ∀ (j : Nat) (i' : Std.Usize), j < k → o[j]! = some i' → i'.val < i.val)
    (hhi : ∀ (j : Nat) (i' : Std.Usize), k < j → o[j]! = some i' → i.val < i'.val) :
    Mono (o.set k (some i)) := by
  intro j1 j2 i1 i2 hlt h1 h2
  rw [getElem!_set_opt o k _ _ hk] at h1 h2
  by_cases e1 : j1 = k
  · subst e1
    have : j2 ≠ j1 := by agrind
    rw [ite_eq_right this] at h2; rw [ite_eq_left rfl] at h1; cases h1; exact hhi j2 i2 hlt h2
  · by_cases e2 : j2 = k
    · subst e2; rw [ite_eq_right e1] at h1; rw [ite_eq_left rfl] at h2; cases h2; exact hlo j1 i1 hlt h1
    · rw [ite_eq_right e1] at h1; rw [ite_eq_right e2] at h2; exact hm j1 j2 i1 i2 hlt h1 h2

/-- The prefix loop. -/
theorem matches_loop1_spec (a b : Slice Std.U32) (out : alloc.vec.Vec (Option Std.Usize))
    (p : Std.Usize)
    (hl : out.length = b.length) (hpa : p.val ≤ a.length) (hpb : p.val ≤ b.length)
    (hpre : ∀ j : Nat, j < p.val → ∃ i : Std.Usize, out.val[j]! = some i ∧ i.val = j)
    (hnone : ∀ j : Nat, p.val ≤ j → out.val[j]! = none)
    (hs : Sound a b out.val) (hm : Mono out.val) :
    matches_loop1 a b out p ⦃ r p' =>
      r.length = b.length ∧ p'.val ≤ a.length ∧ p'.val ≤ b.length ∧
      (∀ j : Nat, j < p'.val → ∃ i : Std.Usize, r.val[j]! = some i ∧ i.val = j) ∧
      (∀ j : Nat, p'.val ≤ j → r.val[j]! = none) ∧ Sound a b r.val ∧ Mono r.val ∧
      (p'.val = a.length ∨ p'.val = b.length ∨ a.val[p'.val]! ≠ b.val[p'.val]!) ⦄ := by
  unfold matches_loop1
  apply loop.spec_decr_nat (fun (x : alloc.vec.Vec (Option Std.Usize) × Std.Usize) => a.length - x.2.val)
    (fun x => x.1.length = b.length ∧ x.2.val ≤ a.length ∧ x.2.val ≤ b.length ∧
      (∀ j : Nat, j < x.2.val → ∃ i : Std.Usize, x.1.val[j]! = some i ∧ i.val = j) ∧
      (∀ j : Nat, x.2.val ≤ j → x.1.val[j]! = none) ∧ Sound a b x.1.val ∧ Mono x.1.val)
  · rintro ⟨o, q⟩ ⟨h1, h2, h3, h4, h5, h6, h7⟩
    unfold matches_loop1.body
    step*
    · simp only at h1 h2 h3 h4 h5 h6 h7
      subst index_mut_back_post
      have hq : q.val < o.val.length := by scalar_tac
      have hqa : q.val < a.length := by scalar_tac
      have hqb : q.val < b.length := by scalar_tac
      have heq : a.val[q.val]! = b.val[q.val]! := by
        rw [getElem!_pos a.val q.val (by scalar_tac), getElem!_pos b.val q.val (by scalar_tac)]
        rwa [← i2_post, ← i3_post]
      simp only [alloc.vec.Vec.set_val_eq]
      refine ⟨by simp [alloc.vec.Vec.length] at h1 ⊢; agrind, by agrind, by agrind, ?_, ?_,
        sound_set a b _ _ _ h6 hq hqb hqa heq, mono_set _ _ _ h7 hq ?_ ?_, by agrind⟩
      · intro j hj
        rw [getElem!_set_opt _ _ _ _ hq]
        by_cases e : j = q.val
        · exact ⟨q, by rw [ite_eq_left e], e.symm⟩
        · rw [ite_eq_right e]; exact h4 j (by agrind)
      · intro j hj
        rw [getElem!_set_opt _ _ _ _ hq]
        have : j ≠ q.val := by agrind
        rw [ite_eq_right this]; exact h5 j (by agrind)
      · intro j i' hj h
        obtain ⟨i'', h', e⟩ := h4 j hj
        rw [h] at h'; cases h'; agrind
      · intro j i' hj h
        rw [h5 j (by agrind)] at h; cases h
    · simp only at h1 h2 h3 h4 h5 h6 h7
      refine ⟨h1, h2, h3, h4, h5, h6, h7, Or.inr (Or.inr ?_)⟩
      rw [getElem!_pos a.val q.val (by scalar_tac), getElem!_pos b.val q.val (by scalar_tac)]
      rwa [← i2_post, ← i3_post]
    · simp only at h1 h2 h3 h4 h5 h6 h7
      exact ⟨h1, h2, h3, h4, h5, h6, h7, Or.inr (Or.inl (by scalar_tac))⟩
    · simp only at h1 h2 h3 h4 h5 h6 h7
      exact ⟨h1, h2, h3, h4, h5, h6, h7, Or.inl (by scalar_tac)⟩
  · exact ⟨hl, hpa, hpb, hpre, hnone, hs, hm⟩

/-- What the suffix loop keeps, `p` being where the prefix stopped and `s` the suffix so far. -/
def SufInv (a b : Slice Std.U32) (p s : Nat) (o : alloc.vec.Vec (Option Std.Usize)) : Prop :=
  o.length = b.length ∧ p + s ≤ a.length ∧ p + s ≤ b.length ∧
  (∀ j : Nat, j < p → ∃ i : Std.Usize, o.val[j]! = some i ∧ i.val = j) ∧
  (∀ j : Nat, p ≤ j → j + s < b.length → o.val[j]! = none) ∧
  Sound a b o.val ∧ Mono o.val ∧
  (∀ (j : Nat) (i : Std.Usize), o.val[j]! = some i → b.length ≤ j + s → a.length ≤ i.val + s)

/-- The suffix loop. -/
theorem matches_loop2_spec (a b : Slice Std.U32) (out : alloc.vec.Vec (Option Std.Usize))
    (p s : Std.Usize) (h : SufInv a b p.val s.val out) :
    matches_loop2 a b out p s ⦃ r s' => SufInv a b p.val s'.val r ⦄ := by
  unfold matches_loop2
  apply loop.spec_decr_nat (fun (x : alloc.vec.Vec (Option Std.Usize) × Std.Usize) => a.length - x.2.val)
    (fun x => SufInv a b p.val x.2.val x.1)
  · rintro ⟨o, q⟩ hinv
    obtain ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩ := hinv
    simp only at h1 h2 h3 h4 h5 h6 h7 h8
    unfold matches_loop2.body
    step*
    · subst index_mut_back_post
      have hk : i17.val < o.val.length := by scalar_tac
      have hkb : i17.val < b.length := by scalar_tac
      have hia : i14.val < a.length := by scalar_tac
      have hk' : i17.val = b.length - 1 - q.val := by scalar_tac
      have hi' : i14.val = a.length - 1 - q.val := by scalar_tac
      have heq : a.val[i14.val]! = b.val[i17.val]! := by
        rw [getElem!_pos a.val i14.val (by scalar_tac), getElem!_pos b.val i17.val (by scalar_tac)]
        have e1 : i6 = i14 := by scalar_tac
        have e2 : i10 = i17 := by scalar_tac
        subst e1 e2
        rwa [← i7_post, ← i11_post]
      have hv : (o.set i17 (some i14)).val = o.val.set i17.val (some i14) := by
        simp [alloc.vec.Vec.set]
      unfold SufInv
      rw [hv]
      refine ⟨⟨by simp [alloc.vec.Vec.length] at h1 ⊢; agrind, by scalar_tac, by scalar_tac, ?_, ?_,
        sound_set a b _ _ _ h6 hk hkb hia heq, mono_set _ _ _ h7 hk ?_ ?_, ?_⟩, by scalar_tac⟩
      · intro j hj
        have : j ≠ i17.val := by scalar_tac
        rw [getElem!_set_opt _ _ _ _ hk, ite_eq_right this]; exact h4 j hj
      · intro j hj hjs
        have : j ≠ i17.val := by scalar_tac
        rw [getElem!_set_opt _ _ _ _ hk, ite_eq_right this]; exact h5 j hj (by scalar_tac)
      · intro j i' hj h
        by_cases hjp : j < p.val
        · obtain ⟨i'', h', e⟩ := h4 j hjp
          rw [h] at h'; cases h'; scalar_tac
        · rw [h5 j (by scalar_tac) (by scalar_tac)] at h; cases h
      · intro j i' hj h
        have := h8 j i' h (by scalar_tac)
        scalar_tac
      · intro j i' h hj
        rw [getElem!_set_opt _ _ _ _ hk] at h
        by_cases e : j = i17.val
        · rw [ite_eq_left e] at h; cases h; scalar_tac
        · rw [ite_eq_right e] at h
          have := h8 j i' h (by scalar_tac)
          scalar_tac
    · exact ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩
    · exact ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩
    · exact ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩
  · exact h

/-- The inner loop of the table: it keeps the table's length and never fails. -/
theorem matches_loop3_loop0_spec (a b : Slice Std.U32) (p w i j : Std.Usize)
    (table : alloc.vec.Vec Std.Usize) (n : Nat)
    (hw : 1 ≤ w.val) (hi : i.val < n) (hj : j.val ≤ w.val - 1)
    (ha : p.val + n ≤ a.length) (hb : p.val + (w.val - 1) ≤ b.length)
    (ht : table.length = (n + 1) * w.val) :
    matches_loop3_loop0 a b p w table i j ⦃ t => t.length = (n + 1) * w.val ⦄ := by
  unfold matches_loop3_loop0
  apply loop.spec_decr_nat (fun (x : alloc.vec.Vec Std.Usize × Std.Usize) => x.2.val)
    (fun x => x.2.val ≤ w.val - 1 ∧ x.1.length = (n + 1) * w.val)
  · rintro ⟨t, q⟩ ⟨h1, h2⟩
    simp only at h1 h2
    have hmax : (n + 1) * w.val ≤ Std.Usize.max := by scalar_tac
    have hiw : (i.val + 1) * w.val ≤ n * w.val := Nat.mul_le_mul_right _ hi
    have hnw : (n + 1) * w.val = n * w.val + w.val := Nat.succ_mul _ _
    have hiw' : (i.val + 1) * w.val = i.val * w.val + w.val := Nat.succ_mul _ _
    unfold matches_loop3_loop0.body
    step*
    · split
      · step*
        subst index_mut_back_post
        refine ⟨by scalar_tac, by simp [h2], by scalar_tac⟩
      · step*
        · split
          · step*
            subst index_mut_back_post
            refine ⟨by scalar_tac, by simp [h2], by scalar_tac⟩
          · step*
            subst index_mut_back_post
            refine ⟨by scalar_tac, by simp [h2], by scalar_tac⟩
  · exact ⟨hj, ht⟩

/-- The outer loop of the table: it keeps the table's length and never fails. -/
theorem matches_loop3_spec (a b : Slice Std.U32) (p m w i : Std.Usize)
    (table : alloc.vec.Vec Std.Usize) (n : Nat)
    (hw : w.val = m.val + 1) (hi : i.val ≤ n)
    (ha : p.val + n ≤ a.length) (hb : p.val + m.val ≤ b.length)
    (ht : table.length = (n + 1) * w.val) :
    matches_loop3 a b p m w table i ⦃ t => t.length = (n + 1) * w.val ⦄ := by
  unfold matches_loop3
  apply loop.spec_decr_nat (fun (x : alloc.vec.Vec Std.Usize × Std.Usize) => x.2.val)
    (fun x => x.2.val ≤ n ∧ x.1.length = (n + 1) * w.val)
  · rintro ⟨t, q⟩ ⟨h1, h2⟩
    simp only at h1 h2
    unfold matches_loop3.body
    step*
    · step with matches_loop3_loop0_spec a b p w i1 m t n (by scalar_tac) (by scalar_tac)
        (by scalar_tac) ha (by scalar_tac) h2
      refine ⟨by scalar_tac, by assumption, by scalar_tac⟩
  · exact ⟨hi, ht⟩

/-- What the traceback keeps: matches before column `j` are before row `i`, the rest of the middle
is unmatched, and the suffix's matches are past the middle. -/
def TraceInv (a b : Slice Std.U32) (p n m i j : Nat) (o : alloc.vec.Vec (Option Std.Usize)) : Prop :=
  o.length = b.length ∧ i ≤ n ∧ j ≤ m ∧ Sound a b o.val ∧ Mono o.val ∧
  (∀ (k : Nat) (v : Std.Usize), o.val[k]! = some v → k < p + j → v.val < p + i) ∧
  (∀ k : Nat, p + j ≤ k → k < p + m → o.val[k]! = none) ∧
  (∀ (k : Nat) (v : Std.Usize), o.val[k]! = some v → p + m ≤ k → p + n ≤ v.val)

set_option maxHeartbeats 1000000 in
/-- The traceback loop. -/
theorem matches_loop4_spec (a b : Slice Std.U32) (out : alloc.vec.Vec (Option Std.Usize))
    (p n m w : Std.Usize) (table : alloc.vec.Vec Std.Usize) (i j : Std.Usize)
    (hw : w.val = m.val + 1) (ha : p.val + n.val ≤ a.length) (hb : p.val + m.val ≤ b.length)
    (ht : table.length = (n.val + 1) * w.val)
    (h : TraceInv a b p.val n.val m.val i.val j.val out) :
    matches_loop4 a b out p n m w table i j ⦃ r =>
      r.length = b.length ∧ Sound a b r.val ∧ Mono r.val ⦄ := by
  unfold matches_loop4
  apply loop.spec_decr_nat
    (fun (x : alloc.vec.Vec (Option Std.Usize) × Std.Usize × Std.Usize) =>
      (n.val - x.2.1.val) + (m.val - x.2.2.val))
    (fun x => TraceInv a b p.val n.val m.val x.2.1.val x.2.2.val x.1)
  · rintro ⟨o, q, r⟩ hinv
    obtain ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩ := hinv
    simp only at h1 h2 h3 h4 h5 h6 h7 h8
    have hnw : (n.val + 1) * w.val = n.val * w.val + w.val := Nat.succ_mul _ _
    have hmax : (n.val + 1) * w.val ≤ Std.Usize.max := by scalar_tac
    have hmul : (q.val + 1) * w.val ≤ (n.val + 1) * w.val := Nat.mul_le_mul_right _ (by scalar_tac)
    have hqw : (q.val + 1) * w.val = q.val * w.val + w.val := Nat.succ_mul _ _
    by_cases hq : q.val < n.val
    · have hmul' : (q.val + 1) * w.val ≤ n.val * w.val := Nat.mul_le_mul_right _ hq
      unfold matches_loop4.body
      step*
      · subst index_mut_back_post
        have hk : i3.val < o.val.length := by scalar_tac
        have hkb : i3.val < b.length := by scalar_tac
        have hia : i1.val < a.length := by scalar_tac
        have heq : a.val[i1.val]! = b.val[i3.val]! := by
          rw [getElem!_pos a.val i1.val (by scalar_tac), getElem!_pos b.val i3.val (by scalar_tac)]
          rwa [← i2_post, ← i4_post]
        have hv : (o.set i3 (some i1)).val = o.val.set i3.val (some i1) := by
          simp [alloc.vec.Vec.set]
        unfold TraceInv
        rw [hv]
        refine ⟨⟨by rw [alloc.vec.Vec.set_length]; exact h1, by scalar_tac, by scalar_tac,
          sound_set a b _ _ _ h4 hk hkb hia heq, mono_set _ _ _ h5 hk ?_ ?_, ?_, ?_, ?_⟩,
          by scalar_tac⟩
        · intro k v hk' h
          have := h6 k v h (by scalar_tac)
          scalar_tac
        · intro k v hk' h
          by_cases hkm : k < p.val + m.val
          · rw [h7 k (by scalar_tac) hkm] at h; cases h
          · have := h8 k v h (by scalar_tac)
            scalar_tac
        · intro k v h hk'
          rw [getElem!_set_opt _ _ _ _ hk] at h
          by_cases e : k = i3.val
          · rw [ite_eq_left e] at h; cases h; scalar_tac
          · rw [ite_eq_right e] at h
            have := h6 k v h (by scalar_tac)
            scalar_tac
        · intro k hk1 hk2
          have e : k ≠ i3.val := by scalar_tac
          rw [getElem!_set_opt _ _ _ _ hk, ite_eq_right e]
          exact h7 k (by scalar_tac) hk2
        · intro k v h hk'
          rw [getElem!_set_opt _ _ _ _ hk] at h
          have e : k ≠ i3.val := by scalar_tac
          rw [ite_eq_right e] at h
          exact h8 k v h hk'
      · refine ⟨⟨h1, by scalar_tac, h3, h4, h5, ?_, h7, h8⟩, by scalar_tac⟩
        intro k v h hk'
        have := h6 k v h hk'
        scalar_tac
      · refine ⟨⟨h1, h2, by scalar_tac, h4, h5, ?_, ?_, h8⟩, by scalar_tac⟩
        · intro k v h hk'
          by_cases e : k = p.val + r.val
          · rw [h7 k (by scalar_tac) (by scalar_tac)] at h; cases h
          · exact h6 k v h (by scalar_tac)
        · intro k hk1 hk2
          exact h7 k (by scalar_tac) hk2
    · unfold matches_loop4.body
      step*
  · exact h

theorem sound_none (a b : Slice Std.U32) (o : List (Option Std.Usize)) (h : ∀ j : Nat, o[j]! = none) :
    Sound a b o := by
  intro j i hj; rw [h j] at hj; cases hj

theorem mono_none (o : List (Option Std.Usize)) (h : ∀ j : Nat, o[j]! = none) : Mono o := by
  intro j1 j2 i1 i2 _ h1; rw [h j1] at h1; cases h1

/-- **The theorem.** `matches` never panics, gives one entry per line of `b`, matches only equal
lines, never matches a line of `a` twice or crosses two matches; and when `a` and `b` are the same,
every line matches itself. -/
theorem matches_spec (a b : Slice Std.U32) (max_cells : Std.Usize)
    (ha : a.length < Std.Usize.max) (hb : b.length < Std.Usize.max) :
    «matches» a b max_cells ⦃ out =>
      out.length = b.length ∧ Sound a b out.val ∧ Mono out.val ∧
      (a.val = b.val → ∀ j : Nat, j < b.length → ∃ i : Std.Usize, out.val[j]! = some i ∧ i.val = j) ⦄ := by
  unfold «matches»
  step with matches_loop0_spec b (alloc.vec.Vec.new (Option Std.Usize)) (by simp)
    (by intro j; simp; rfl)
  step with matches_loop1_spec a b out 0#usize out_post (by simp) (by simp)
    (by intro j hj; simp at hj) (by intro j _; exact out_post1 j)
    (sound_none a b _ out_post1) (mono_none _ out_post1)
  step with matches_loop2_spec a b out1 p 0#usize
    ⟨out1_post, by simpa using out1_post1, by simpa using out1_post2, out1_post3,
      by intro j hj _; exact out1_post4 j hj, out1_post5, out1_post6,
      by intro j i h hb; rw [out1_post4 j (by simp at hb; scalar_tac)] at h; cases h⟩
  obtain ⟨s1, s2, s3, s4, s5, s6, s7, s8⟩ := out2_post
  have honest : a.val = b.val → ∀ j : Nat, j < b.length →
      ∃ i : Std.Usize, out2.val[j]! = some i ∧ i.val = j := by
    intro e j hj
    have hab : a.length = b.length := by simp [Slice.length, e]
    have hp : p.val = b.length := by
      rcases out1_post7 with h | h | h
      · scalar_tac
      · exact h
      · exact absurd (by rw [e]) h
    exact s4 j (by scalar_tac)
  step*
  subst_vars
  simp only at o_post
  have hc : cells.val = (n.val + 1) * w.val := by scalar_tac
  · step with matches_loop3_spec a b p m w n table n.val (by scalar_tac) (by scalar_tac)
      (by scalar_tac) (by scalar_tac) (by scalar_tac)
    have t6 : ∀ (k : Nat) (v : Std.Usize), out2.val[k]! = some v → k < p.val + 0 → v.val < p.val + 0 := by
      intro k v h hk
      obtain ⟨i, h', e⟩ := s4 k (by simpa using hk)
      rw [h] at h'; cases h'; scalar_tac
    have t7 : ∀ k : Nat, p.val + 0 ≤ k → k < p.val + m.val → out2.val[k]! = none := by
      intro k hk1 hk2
      exact s5 k (by simpa using hk1) (by scalar_tac)
    have t8 : ∀ (k : Nat) (v : Std.Usize), out2.val[k]! = some v → p.val + m.val ≤ k →
        p.val + n.val ≤ v.val := by
      intro k v h hk
      have := s8 k v h (by scalar_tac)
      scalar_tac
    step with matches_loop4_spec a b out2 p n m w table1 0#usize 0#usize (by scalar_tac)
      (by scalar_tac) (by scalar_tac) (by scalar_tac)
      ⟨s1, by simp, by simp, s6, s7, by simpa using t6, by simpa using t7, t8⟩
    refine ⟨out_post, out_post1, out_post2, ?_⟩
    intro e
    have hab : a.length = b.length := by simp [Slice.length, e]
    rcases out1_post7 with h | h | h
    · scalar_tac
    · scalar_tac
    · exact absurd (by rw [e]) h

end matching
