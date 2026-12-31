/-!
Why the words of a preview never come from sound with a hole or a repeated part
(`Listeners::hear` in src/live.rs).

The page sends the sound of a recording in pieces. Each says how many samples came before
it. A piece is only heard if that is exactly the number heard so far; otherwise the preview
ends. Requests can be lost, sent twice or arrive in another order.

The theorem says: if every piece is a true part of the recording, what was heard is always a
beginning of the recording. This is about a model of the code, and says nothing about whether
the words are right.
-/

/-- A piece of sound, and the number of samples before it. -/
structure Piece (S : Type) where
  start : Nat
  sound : List S

/-- What has been heard after a piece, or `none` if the preview ended. -/
def hear {S : Type} (heard : List S) (p : Piece S) : Option (List S) :=
  if p.start = heard.length then some (heard ++ p.sound) else none

/-- A piece that was really cut out of the recording at its place. -/
def Cut {S : Type} (recording : List S) (p : Piece S) : Prop :=
  p.sound <+: recording.drop p.start

theorem one {S : Type} (recording heard next : List S) (p : Piece S)
    (before : heard <+: recording) (cut : Cut recording p) (ok : hear heard p = some next) :
    next <+: recording := by
  unfold hear at ok
  split at ok
  · next fits =>
    cases ok
    obtain ⟨rest, whole⟩ := before
    obtain ⟨more, tail⟩ := cut
    rw [fits, ← whole, List.drop_left] at tail
    exact ⟨more, by rw [List.append_assoc, tail, whole]⟩
  · cases ok

theorem heard_is_a_beginning {S : Type} (recording : List S) (pieces : List (Piece S))
    (cut : ∀ p ∈ pieces, Cut recording p) (heard last : List S) (before : heard <+: recording)
    (ok : pieces.foldlM hear heard = some last) : last <+: recording := by
  induction pieces generalizing heard with
  | nil => cases ok; exact before
  | cons p rest again =>
    rw [List.foldlM_cons] at ok
    cases h : hear heard p with
    | none => rw [h] at ok; cases ok
    | some next =>
      rw [h] at ok
      exact again (fun q m => cut q (List.mem_cons_of_mem _ m)) next
        (one recording heard next p before (cut p (List.mem_cons_self _ _)) h) ok

/-- The check is needed: a piece sent twice would be heard twice. -/
example : hear [1, 2] ⟨0, [1, 2]⟩ = none := by decide
