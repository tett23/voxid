--------------------------- MODULE WaitingImport ---------------------------
(* A change of config.toml and an OBS scene that both wait for the end of a *)
(* recovery, and the stops that were accepted meanwhile (root ADR 0287,     *)
(* sections 2 to 4). Each request is one step. The graph, the devices and   *)
(* the queue are in InputTopology. Here a refusal for want of places is     *)
(* only a delay: Import and Apply may happen at any later time.             *)
EXTENDS Naturals, Sequences
CONSTANTS MaxEv,      \* bound of the exploration
          KeepBy,     \* the OFFs that are laid over the file that waits:
                      \* "all" | "scenes": without those of clients |
                      \* "waiting": only those of the scene that waits | "none"
          Says,       \* subset of {"on", "off"}: what clients send
          Release,    \* TRUE: an accepted ON ends the keeping of an OFF
          OrderRule,  \* "received" | "sceneFirst"
          Resave      \* "keep" | "forget": the kept OFFs when the file that waits
                      \* is saved again
Ids == {1, 2}
Vals == {"on", "off"}
VARIABLES conf,    \* the configuration
          base,    \* the file as last taken in, with what scenes changed (UnsavedEdits)
          rec,     \* TRUE: a recovery runs
          wait,    \* what waits, in the order received: "file", "scene"
          file, scene, later,  \* contents; "keep": the scene does not hold the item
          stopped, \* ids whose OFF is laid over the file (StopsOverFile)
          kept,    \* ghost: ids that a refused scene turned off and nothing on since
                   \* then; no import was done, and something still waits
          word,    \* ghost: the last value asked for, "any" if a file may decide
          n
vars == <<conf, base, rec, wait, file, scene, later, stopped, kept, word, n>>
Nothing == [i \in Ids |-> "keep"]
Waits(x) == \E k \in DOMAIN wait : wait[k] = x
Without(x) == SelectSeq(wait, LAMBDA y : y # x)
Over(top, m) == [i \in Ids |-> IF top[i] = "keep" THEN m[i] ELSE top[i]]
OffsOf(s) == {i \in Ids : s[i] = "off"}
OnsOf(s) == {i \in Ids : s[i] = "on"}
Event == n < MaxEv /\ n' = n + 1

Init == /\ conf \in [Ids -> Vals] /\ base = conf /\ rec = TRUE /\ wait = <<>>
        /\ file = Nothing /\ scene = Nothing /\ later = Nothing
        /\ stopped = {} /\ kept = {} /\ word = [i \in Ids |-> "any"] /\ n = 0

(* An ON that a waiting file with OFF may still undo is not claimed. *)
Claim(i, v) == IF v = "on" /\ Waits("file") /\ file[i] = "off" THEN "any" ELSE v
(* A scene that is replaced or thrown away no longer claims its ONs.  *)
Lost(w) == [i \in Ids |-> IF scene[i] = "on" /\ later[i] = "keep" /\ w[i] = "on"
                              THEN "any" ELSE w[i]]
Freed(S) == IF Release THEN stopped \ S ELSE stopped
Rest(w, S) == IF w = <<>> THEN {} ELSE S

(* A client turns an input on or off. *)
Client(i, v) ==
  /\ Event /\ conf' = [conf EXCEPT ![i] = v]
  /\ later' = IF Waits("scene") THEN [later EXCEPT ![i] = v] ELSE later
  /\ stopped' = IF v = "on" THEN Freed({i})
                ELSE IF KeepBy = "all" /\ Waits("file") THEN stopped \cup {i} ELSE stopped
  /\ kept' = IF v = "on" THEN kept \ {i} ELSE kept
  /\ word' = [word EXCEPT ![i] = Claim(i, v)]
  /\ UNCHANGED <<base, rec, wait, file, scene>>
(* The file is saved. It may undo any earlier OFF except those of a refused *)
(* scene, which stay in either order.                                        *)
FileCome(f) ==
  /\ Event /\ ~Waits("file") /\ file' = f /\ wait' = Append(wait, "file")
  /\ word' = [i \in Ids |-> IF word[i] = "off" /\ i \in kept THEN "off" ELSE "any"]
  /\ UNCHANGED <<conf, base, rec, scene, later, stopped, kept>>
(* It is saved again while it waits: the place and the kept OFFs stay, and   *)
(* the import reads the file as it is then.                                 *)
FileAgain(f) ==
  /\ Event /\ Waits("file") /\ f # file /\ file' = f
  /\ word' = [i \in Ids |-> IF word[i] = "on" /\ f[i] = "off" THEN "any" ELSE word[i]]
  /\ stopped' = IF Resave = "keep" THEN stopped ELSE {}
  /\ UNCHANGED <<conf, base, rec, wait, scene, later, kept>>
(* What a scene leaves of the kept OFFs of earlier scenes. *)
Carried == IF KeepBy \in {"all", "scenes"} THEN stopped ELSE {}
Kept(S) == IF KeepBy = "none" THEN {} ELSE S
(* A scene that only turns inputs on or off takes effect at once.  *)
SceneDone(s) ==
  /\ Event /\ conf' = Over(s, conf)
  /\ base' = [i \in Ids |-> IF conf'[i] # conf[i] THEN conf'[i] ELSE base[i]]
  /\ wait' = Without("scene")
  /\ stopped' = IF KeepBy \in {"all", "scenes"}
                THEN Rest(wait', Freed(OnsOf(s)) \cup OffsOf(s)) ELSE {}
  /\ kept' = Rest(wait', kept \ OnsOf(s))
  /\ word' = [i \in Ids |-> IF s[i] = "keep" THEN Lost(word)[i] ELSE Claim(i, s[i])]
  /\ scene' = Nothing /\ later' = Nothing
  /\ UNCHANGED <<rec, file>>
(* Any other one is refused: its OFFs at once, the rest waits. *)
SceneWaits(s) ==
  /\ Event /\ conf' = [i \in Ids |-> IF s[i] = "off" THEN "off" ELSE conf[i]]
  /\ base' = [i \in Ids |-> IF conf'[i] # conf[i] THEN conf'[i] ELSE base[i]]
  /\ stopped' = Kept(Carried \cup OffsOf(s)) /\ kept' = kept \cup OffsOf(s)
  /\ word' = [i \in Ids |-> IF s[i] = "keep" THEN Lost(word)[i] ELSE s[i]]
  /\ wait' = Append(Without("scene"), "scene") /\ scene' = s /\ later' = Nothing
  /\ UNCHANGED <<rec, file>>
(* The settings of OBS changed, or the scene fails for another reason. *)
SceneDropped ==
  /\ Event /\ Waits("scene") /\ wait' = Without("scene")
  /\ scene' = Nothing /\ later' = Nothing /\ word' = Lost(word)
  /\ stopped' = Rest(wait', Carried) /\ kept' = Rest(wait', kept)
  /\ UNCHANGED <<conf, base, rec, file>>
Next1(x) == Waits(x) /\ (Head(wait) = x \/ (OrderRule = "sceneFirst" /\ x = "scene"))
(* recent: the last edit of a client is at most 60 s old; otherwise the     *)
(* file wins everywhere (UNSAVED_EDIT_LIFETIME).                            *)
Import ==
  /\ ~rec /\ Next1("file")
  /\ \E recent \in BOOLEAN :
       conf' = [i \in Ids |-> IF i \in stopped THEN "off"
                              ELSE IF recent /\ conf[i] # base[i] THEN conf[i] ELSE file[i]]
  /\ base' = file /\ file' = Nothing /\ wait' = Without("file")
  /\ stopped' = {} /\ kept' = {} /\ UNCHANGED <<rec, scene, later, word, n>>
(* An import that fails for another reason lets the scene go on. *)
ImportFails ==
  /\ Event /\ ~rec /\ Next1("file") /\ file' = Nothing /\ wait' = Without("file")
  /\ stopped' = {} /\ kept' = {} /\ UNCHANGED <<conf, base, rec, scene, later, word>>
Apply ==
  /\ ~rec /\ Next1("scene")
  /\ conf' = Over(later, Over(scene, conf))
  /\ base' = [i \in Ids |-> IF conf'[i] # conf[i] THEN conf'[i] ELSE base[i]]
  /\ scene' = Nothing /\ later' = Nothing /\ wait' = Without("scene")
  /\ LET ons == OnsOf(Over(later, scene)) IN    \* the scene is accepted now
     /\ stopped' = Rest(wait', IF KeepBy \in {"all", "scenes"} THEN Freed(ons) ELSE {})
     /\ kept' = Rest(wait', kept \ ons)
  /\ UNCHANGED <<rec, file, word, n>>
Recovered == rec /\ rec' = FALSE
             /\ UNCHANGED <<conf, base, wait, file, scene, later, stopped, kept, word, n>>
Recover == Event /\ ~rec /\ rec' = TRUE
           /\ UNCHANGED <<conf, base, wait, file, scene, later, stopped, kept, word>>
Next == \/ \E i \in Ids, v \in Says : Client(i, v)
        \/ \E f \in [Ids -> Vals] : FileCome(f) \/ FileAgain(f)
        \/ \E s \in [Ids -> Vals \cup {"keep"}] : s # Nothing /\ (SceneDone(s) \/ SceneWaits(s))
        \/ SceneDropped \/ Import \/ ImportFails \/ Apply \/ Recovered \/ Recover
Spec == Init /\ [][Next]_vars

(* No step undoes an OFF that was accepted after the file was first saved.  *)
StopsSurvive == \A i \in Ids : word[i] = "off" => conf[i] = "off"
(* Once nothing waits, an ON that was the last word is on. *)
OnWins == ~rec /\ wait = <<>> => \A i \in Ids : word[i] = "on" => conf[i] = "on"
Importing == ~rec /\ Next1("file")
NeverLaidOver == ~(Importing /\ \E i \in stopped : file[i] = "on")
NeverTurnedOnBetween == ~(Importing /\ \E i \in Ids : scene[i] = "off" /\ word[i] = "on")
NeverSceneFirst == ~(Waits("scene") /\ Waits("file") /\ Head(wait) = "scene" /\ ~rec)
=============================================================================
