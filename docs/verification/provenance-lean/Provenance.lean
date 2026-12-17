/-
Which lines of a push mek may call an agent's: replaying proven edits labels a line the agent's only
when a proven edit wrote it, and everything else is unaccounted (docs/verification/provenance.md).

The model: a file is a list of lines, each with a tag. An edit replaces `del` lines at `pos` with
`ins`. mek replays its log of edit records on the base commit; a record's lines are tagged the
agent's only when it names a response and that (response, edit) pair is one the provider sent.
Lines of the push that the replay doesn't produce come in through gap edits, which name no response.

Assumed, not modeled: `sent` is exactly what the provider sent, so a provider proof verifies for a
pair only when it is in `sent` (the notary doesn't collude, TLS and SHA-256 hold); a record's
signature binds it to the user's key; a line stands for its content. Core Lean only, no Mathlib.
-/

namespace Provenance

/-- A tool call's edit: replace `del` lines at `pos` with `ins`. -/
structure Edit (L : Type) where
  pos : Nat
  del : Nat
  ins : List L
  deriving DecidableEq

/-- A record in mek's log: an edit and the response it claims to come from, if any. -/
structure Entry (L R : Type) where
  edit : Edit L
  resp : Option R

/-- Where a line of the replayed file came from. -/
inductive Tag (R : Type) where
  | base
  | agent (r : R)
  | unaccounted
  deriving DecidableEq

abbrev File (L R : Type) := List (L × Tag R)

variable {L R : Type} [DecidableEq L] [DecidableEq R]

/-- Apply an edit, tagging the lines it inserts. -/
def apply (e : Edit L) (t : Tag R) (f : File L R) : File L R :=
  f.take e.pos ++ e.ins.map (fun l => (l, t)) ++ f.drop (e.pos + e.del)

/-- The tag mek gives an entry's lines: the agent's only with a proven response. -/
def tagOf (sent : List (R × Edit L)) (e : Entry L R) : Tag R :=
  match e.resp with
  | some r => if (r, e.edit) ∈ sent then Tag.agent r else Tag.unaccounted
  | none => Tag.unaccounted

def start (base : List L) : File L R := base.map (fun l => (l, Tag.base))

def replayFrom (sent : List (R × Edit L)) (f : File L R) : List (Entry L R) → File L R
  | [] => f
  | e :: es => replayFrom sent (apply e.edit (tagOf sent e) f) es

/-- The labels of a push: the log replayed on the base, then the gap edits that turn the replay
    into the pushed tree, which name no response. -/
def label (sent : List (R × Edit L)) (base : List L) (log gaps : List (Entry L R)) : File L R :=
  replayFrom sent (start base) (log ++ gaps)

def content (f : File L R) : List L := f.map Prod.fst

omit [DecidableEq L] [DecidableEq R] in
/-- A line of an applied edit was in the file before or was inserted, with the edit's tag. -/
theorem mem_apply {e : Edit L} {t : Tag R} {f : File L R} {x : L × Tag R}
    (h : x ∈ apply e t f) : x ∈ f ∨ (x.2 = t ∧ x.1 ∈ e.ins) := by
  unfold apply at h
  rcases List.mem_append.mp h with h | h
  · rcases List.mem_append.mp h with h | h
    · exact Or.inl (List.mem_of_mem_take h)
    · rcases List.mem_map.mp h with ⟨l, hl, rfl⟩
      exact Or.inr ⟨rfl, hl⟩
  · exact Or.inl (List.mem_of_mem_drop h)

/-- An entry's lines are tagged the agent's only when its response is proven for its edit. -/
theorem tagOf_agent {sent : List (R × Edit L)} {e : Entry L R} {r : R}
    (h : tagOf sent e = Tag.agent r) : e.resp = some r ∧ (r, e.edit) ∈ sent := by
  unfold tagOf at h
  split at h
  · rename_i r' hr
    split at h
    · rename_i hm
      cases h
      exact ⟨hr, hm⟩
    · cases h
  · cases h

/-- What "the agent wrote line l" means: some entry of the log names a response the provider sent
    for that very edit, and the edit inserts l. -/
def ProvenBy (sent : List (R × Edit L)) (es : List (Entry L R)) (l : L) (r : R) : Prop :=
  ∃ e ∈ es, e.resp = some r ∧ (r, e.edit) ∈ sent ∧ l ∈ e.edit.ins

/-- Soundness of the replay from any file: an agent-tagged line was agent-tagged before, or a
    proven entry of the replayed list wrote it. -/
theorem replayFrom_agent (sent : List (R × Edit L)) :
    ∀ (es : List (Entry L R)) (f : File L R) (l : L) (r : R),
      (l, Tag.agent r) ∈ replayFrom sent f es →
        (l, Tag.agent r) ∈ f ∨ ProvenBy sent es l r
  | [], f, l, r, h => Or.inl h
  | e :: es, f, l, r, h => by
    rcases replayFrom_agent sent es _ l r h with h' | ⟨e', he', hr, hs, hi⟩
    · rcases mem_apply h' with hf | ⟨ht, hi⟩
      · exact Or.inl hf
      · obtain ⟨hr, hs⟩ := tagOf_agent ht.symm
        exact Or.inr ⟨e, List.mem_cons_self .., hr, hs, hi⟩
    · exact Or.inr ⟨e', List.mem_cons_of_mem _ he', hr, hs, hi⟩

omit [DecidableEq L] [DecidableEq R] in
/-- The base has no agent lines. -/
theorem start_no_agent (base : List L) (l : L) (r : R) :
    (l, Tag.agent r) ∉ start (R := R) base := by
  intro h
  unfold start at h
  rcases List.mem_map.mp h with ⟨_, _, he⟩
  cases he

/-- **Soundness.** A line of the push is labeled the agent's only if an entry of the log (never a
    gap edit) names a response the provider sent for that edit, and that edit wrote the line. -/
theorem agent_sound (sent : List (R × Edit L)) (base : List L) (log gaps : List (Entry L R))
    (hgaps : ∀ g ∈ gaps, g.resp = none) (l : L) (r : R)
    (h : (l, Tag.agent r) ∈ label sent base log gaps) : ProvenBy sent log l r := by
  rcases replayFrom_agent sent (log ++ gaps) (start base) l r h with h | ⟨e, he, hr, hs, hi⟩
  · exact absurd h (start_no_agent base l r)
  · rcases List.mem_append.mp he with he | he
    · exact ⟨e, he, hr, hs, hi⟩
    · rw [hgaps e he] at hr
      cases hr

/-- **A hook's word counts for nothing.** With no provider proof at all, no line is the agent's,
    whatever the records say. -/
theorem no_proof_no_agent (base : List L) (log gaps : List (Entry L R))
    (hgaps : ∀ g ∈ gaps, g.resp = none) (l : L) (r : R) :
    (l, Tag.agent r) ∉ label [] base log gaps := by
  intro h
  obtain ⟨_, _, _, hs, _⟩ := agent_sound [] base log gaps hgaps l r h
  cases hs

/-- **Unproven records back nothing.** If no entry names a response the provider sent for its
    edit, no line is the agent's. -/
theorem unproven_log_no_agent (sent : List (R × Edit L)) (base : List L)
    (log gaps : List (Entry L R)) (hgaps : ∀ g ∈ gaps, g.resp = none)
    (hlog : ∀ e ∈ log, ∀ r, e.resp = some r → (r, e.edit) ∉ sent) (l : L) (r : R) :
    (l, Tag.agent r) ∉ label sent base log gaps := by
  intro h
  obtain ⟨e, he, hr, hs, _⟩ := agent_sound sent base log gaps hgaps l r h
  exact hlog e he r hr hs

/-- A file whose every line is from the base or the agent's. -/
def AllAccounted (f : File L R) : Prop :=
  ∀ x ∈ f, x.2 = Tag.base ∨ ∃ r, x.2 = Tag.agent r

theorem replayFrom_accounted (sent : List (R × Edit L)) :
    ∀ (es : List (Entry L R)) (f : File L R),
      AllAccounted f → (∀ e ∈ es, ∃ r, e.resp = some r ∧ (r, e.edit) ∈ sent) →
        AllAccounted (replayFrom sent f es)
  | [], _, hf, _ => hf
  | e :: es, f, hf, hes => by
    apply replayFrom_accounted sent es
    · intro x hx
      rcases mem_apply hx with hx | ⟨ht, _⟩
      · exact hf x hx
      · obtain ⟨r, hr, hs⟩ := hes e (List.mem_cons_self ..)
        refine Or.inr ⟨r, ?_⟩
        rw [ht]
        simp [tagOf, hr, hs]
    · intro e' he'
      exact hes e' (List.mem_cons_of_mem _ he')

/-- **Completeness on the honest path.** When every record is proven and the push is exactly the
    replay (no gap edits), no line is unaccounted. -/
theorem honest_all_accounted (sent : List (R × Edit L)) (base : List L) (log : List (Entry L R))
    (hlog : ∀ e ∈ log, ∃ r, e.resp = some r ∧ (r, e.edit) ∈ sent) :
    AllAccounted (label sent base log []) := by
  unfold label
  rw [List.append_nil]
  apply replayFrom_accounted sent log (start base)
  · intro x hx
    unfold start at hx
    rcases List.mem_map.mp hx with ⟨_, _, rfl⟩
    exact Or.inl rfl
  · exact hlog

omit [DecidableEq L] [DecidableEq R] in
/-- Replay keeps the content an edit list makes, whatever the tags: labels never change the tree
    mek compares with the push. -/
theorem content_apply (e : Edit L) (t : Tag R) (f : File L R) :
    content (apply e t f) =
      (content f).take e.pos ++ e.ins ++ (content f).drop (e.pos + e.del) := by
  unfold content apply
  simp [List.map_append, List.map_take, List.map_drop, List.map_map, Function.comp_def]

end Provenance
