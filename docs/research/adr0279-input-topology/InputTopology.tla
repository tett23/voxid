--------------------------- MODULE InputTopology ---------------------------
(* The swap of the input topology of root ADR 0279 (proposed).              *)
(* The control thread, the audio thread, the capture callbacks and the loss *)
(* of a device are separate steps, so each can run between any two steps of *)
(* the others. An audio block may start or not: no fairness on ABegin.      *)
(* Every rule of the design is a constant. A variant config breaks one rule *)
(* and names the property that must fail.                                   *)
EXTENDS Naturals, Sequences, FiniteSets
CONSTANTS
  Start, Goals,   \* the first configuration, and those a change may ask for
  Kinds,          \* subset of {"swap", "rebuild"}: how a change may be planned
  MaxChg, MaxCmd, MaxRec, MaxLost, MaxReop, MaxRecov,  \* bounds of the exploration
  CmdCap, RetCap, \* capacities of the command queue and of the return queue
  Reserve,        \* places of the command queue that only a stop (OFF) may use
  InFlight,       \* 1: wait for the old state. 2: leave one swap unreturned
  TabRule,        \* "push" | "early" | "late": when the id table is renewed
  FullRule,       \* "reserve" | "none": whether CRoom looks for places first
  AckRule,        \* "last" | "each" | "any" | "none": see CMute and Acked
  DropNew,        \* TRUE: a state that was not queued is freed after a stop
  ErrTab,         \* "actual" | "goal": the configuration kept after an error
  AfterStop,      \* "all" | "token" | "payload" | "none": what CDrain discards
  RecRule,        \* "byId" | "index" | "plan": how the recorded input follows
  FreeRule,       \* "closeFirst" | "freeFirst"
  OpenFailRule,   \* "only" | "stop" | "all": what a device that cannot open affects
  RestRule,       \* "do" | "skip": whether step 6 is carried out
  RoomRule,       \* "all" | "swap": whether step 1 also counts the commands of step 6
  RestFail,       \* TRUE: turning an input on in step 6 may fail for some other reason
  AddedRule,      \* "off" | "on": what the driver says of an added input until step 7
  RecoverRule,    \* "refuse" | "table": a change of numbers during a recovery
  SplitRule,      \* "stops" | "none": what is kept of a change that is refused
  GoneRule,       \* "off" | "keep": what becomes of the inputs that a refused change
                  \* removes: "off" turns them off at once
  LiveRule,       \* "count" | "today": whether CLive looks for places first
  SyncRule,       \* "do" | "none" | "offLast" | "oldId" | "oldIx": see CRecovered
  SceneRule,      \* "merge" | "drop" | "diff" | "early": changes after a scene that
                  \* waits; "early": only those of the recovery are laid over it
  RetryRule,      \* "room" | "none": whether a scene that waits is tried again
  NewScene,       \* "replace" | "keepOld": what a newer scene does to it
  HoldRule,       \* "still" | "none": whether a change is refused while lost
                  \* streams wait to be closed
  TouchRule,      \* "leave" | "touch": whether a change that meets a loss on its
                  \* way still opens and closes devices
  SceneStops,     \* "first" | "none": whether the OFFs of a scene that must
                  \* wait are accepted at once
  OutScene,       \* TRUE: scenes are also received while no recovery runs
  Reindex,        \* TRUE: the arrays of the driver follow the new numbers
  Timeout,        \* TRUE: the wait for the old state is bounded
  JoinOnStop      \* TRUE: stop returns after the running block

VARIABLES
  c,    \* control thread
  a,    \* audio thread and the graph it owns
  q,    \* cmd, pay (contents of swaps), ret (old states)
  h,    \* heap: obj[s] is a topology state, ring[r] says whether r is allocated
  d,    \* devices: open streams, lost streams, the ring a callback is writing,
        \* w: the thread that restarts the driver, and
        \* broken (ghost): ids that were lost or could not open since they last opened
  n,    \* counters that bound the exploration
  want, \* ghost: <<id, inc>> of the input being recorded, or None
  bad   \* ghost: names of the violations seen
vars == <<c, a, q, h, d, n, want, bad>>

---------------------------------------------------------------------------
(* Configurations. An entry is [id, dev, on]; the same id with another dev  *)
(* is a reselected input. inc counts how often an id was added, so that an  *)
(* id that was removed and added again is a different input.                *)
E(i, v, o) == [id |-> i, dev |-> v, on |-> o]
Two      == <<E(2, 0, TRUE), E(3, 0, TRUE)>>
Front    == <<E(1, 0, TRUE), E(2, 0, TRUE)>>                      \* add 1, remove 3
FrontOff == <<E(1, 0, TRUE), E(2, 0, FALSE), E(3, 0, TRUE)>>      \* add 1, turn 2 off
Resel    == <<E(2, 0, TRUE), E(3, 1, TRUE)>>                      \* reselect 3
Mixed    == <<E(1, 0, TRUE), E(2, 0, FALSE), E(3, 1, TRUE)>>      \* all at once
Nothing  == <<>>
TwoOff   == <<E(2, 0, FALSE), E(3, 0, TRUE)>>                     \* turn 2 off; no new number
OffBoth  == <<E(1, 0, TRUE), E(2, 0, FALSE), E(3, 0, FALSE)>>     \* add 1, turn two off
Flip     == <<E(1, 0, TRUE), E(2, 0, TRUE), E(3, 0, FALSE)>>      \* from TwoOff: add 1, 2 on, 3 off
GoalsMain == {Two, Front, FrontOff, Resel}
GoalsEdge == {Two, Mixed, Nothing}
GoalsOne  == {Front, FrontOff}
GoalsFront == {Front}
GoalsFrontOff == {FrontOff}
GoalsResel == {Resel}
GoalsMixed == {Mixed}
GoalsNothing == {Nothing}
GoalsTwoOff == {TwoOff}
GoalsRest == {Flip}
GoalsOffBoth == {OffBoth}
GoalsLoss == {Two, FrontOff, Resel}
GoalsBack == {Front, Two}
GoalsRecov == {Front, FrontOff, TwoOff}
GoalsToggle == {Two, TwoOff, FrontOff}
GoalsScene == {Two, Front, FrontOff}
GoalsOffScene == {Front, TwoOff}
GoalsDiff == {Two, TwoOff, Front}

None == <<0, 0>>
Who(e) == <<e.id, e.inc>>
Range(s) == {s[i] : i \in DOMAIN s}
(* What the driver has and the configuration does not, compared anew each    *)
(* time. An input that could not open is not tried again. c.says: ids that  *)
(* the driver calls on although it has not opened them ("on" only).         *)
OffDiff == {i \in DOMAIN c.tab \cap DOMAIN c.drv :
              ~c.tab[i].on /\ (c.drv[i] # 0 \/ c.tab[i].id \in c.faults)}
Closed == {i \in DOMAIN c.tab \cap DOMAIN c.drv :
              c.tab[i].on /\ c.drv[i] = 0 /\ c.tab[i].id \notin c.faults}
OnDiff == {i \in Closed : c.tab[i].id \notin c.says}
Ids(s) == {s[i].id : i \in DOMAIN s}
IxId(s, id) == IF id \in Ids(s) THEN CHOOSE i \in DOMAIN s : s[i].id = id ELSE 0
(* The index in s of the input that e keeps, or 0. *)
IxKept(s, e) == LET i == IxId(s, e.id) IN IF i # 0 /\ s[i].dev = e.dev THEN i ELSE 0
Pick(S) == CHOOSE x \in S : \A y \in S : x <= y
Plain(s) == [i \in DOMAIN s |-> E(s[i].id, s[i].dev, s[i].on)]
Shape(s) == [i \in DOMAIN s |-> <<s[i].id, s[i].dev, s[i].inc>>]

Obj(s) == h.obj[s]
(* A stop may use every place, any other command only those not reserved.   *)
Usable == CmdCap - Reserve
Full == Len(q.cmd) >= Usable
Cmd(k, i, w) == [k |-> k, i |-> i, who |-> w, on |-> FALSE, ser |-> 0]
SetCmd(i, e) == [Cmd("set", i, Who(e)) EXCEPT !.on = e.on]
Push(x) == [q EXCEPT !.cmd = Append(@, x)]
Note(S) == bad' = bad \cup S
If(b, name) == IF b THEN {name} ELSE {}

(* Freeing a state frees the rings it still holds. *)
RingsOf(s) == {Obj(s).ents[i].ring : i \in DOMAIN Obj(s).ents} \ {0}
Freed(hh, s) ==
  LET rs == {hh.obj[s].ents[i].ring : i \in DOMAIN hh.obj[s].ents} \ {0} IN
  [obj  |-> [hh.obj EXCEPT ![s] = [@ EXCEPT !.alive = FALSE, !.ents = <<>>]],
   ring |-> [r \in DOMAIN hh.ring |-> hh.ring[r] /\ r \notin rs]]
FreeBad(s) == If(~Obj(s).alive \/ \E r \in RingsOf(s) : ~h.ring[r], "double-free")

(* The goal, with the inputs that stay as they are now.          *)
Inter == [i \in DOMAIN c.goal |->
            LET j == IxKept(c.prev, c.goal[i]) IN
            IF j = 0 THEN c.goal[i] ELSE [c.goal[i] EXCEPT !.on = c.prev[j].on]]
Gone == SelectSeq(c.prev, LAMBDA e : IxKept(c.goal, e) = 0)
(* The inputs that stay and are turned on or off. *)
Turned == SelectSeq(c.goal, LAMBDA e : LET j == IxKept(c.prev, e) IN
                                       j # 0 /\ e.on # c.prev[j].on)
(* While another thread restarts the driver, the control thread has neither *)
(* the driver nor the graph.                                                *)
Recovering == d.w.pc # "none"
(* A lost stream waits up to 3 s to be closed (waits_to_close of root ADR   *)
(* 0259), because the system may still be moving it. Its mark counts from   *)
(* the start, also before the main loop has looked at it.                   *)
WaitsToClose == ~Recovering /\ d.lost \cap Range(c.drv) # {}
Held == Recovering \/ (HoldRule = "still" /\ WaitsToClose)

---------------------------------------------------------------------------
Init ==
  LET first == [i \in DOMAIN Start |->
                  [id |-> Start[i].id, dev |-> Start[i].dev, on |-> Start[i].on, inc |-> 0]] IN
  /\ c = [pc |-> "idle", tab |-> first, prev |-> first, goal |-> first,
          todo |-> <<>>, k |-> 0, new |-> 0, old |-> 0,
          drv |-> [i \in DOMAIN Start |-> IF Start[i].on THEN i ELSE 0],
          close |-> {}, closing |-> 0, inflight |-> 0,
          res |-> "none", why |-> "none", keep |-> {}, faults |-> {},
          after |-> "idle", pend |-> {}, scene |-> <<>>, over |-> <<>>, off |-> {},
          waits |-> FALSE, says |-> {}, asScene |-> FALSE, older |-> FALSE, carried |-> FALSE]
  /\ a = [pc |-> "idle", out |-> "run", cur |-> 1, held |-> 0, rec |-> 0, epoch |-> 0,
          ser |-> 0, ack |-> 0]
  /\ q = [cmd |-> <<>>, pay |-> <<>>, ret |-> <<>>]
  /\ h = [obj  |-> <<[alive |-> TRUE, born |-> 0,
                      ents |-> [i \in DOMAIN first |->
                         [id |-> first[i].id, dev |-> first[i].dev, inc |-> 0,
                          ring |-> i, from |-> 0, mute |-> 0, on |-> first[i].on]]]>>,
          ring |-> [i \in DOMAIN first |-> TRUE]]
  /\ d = [open |-> {i \in DOMAIN Start : Start[i].on}, lost |-> {}, cb |-> 0, broken |-> {},
          w |-> [pc |-> "none", k |-> 0, on |-> <<>>, closing |-> 0]]
  /\ n = [chg |-> 0, cmd |-> 0, rec |-> 0, lost |-> 0, reop |-> 0, recov |-> 0]
  /\ want = None /\ bad = {}

---------------------------------------------------------------------------
(* Control thread. The daemon answers one request at a time, so a client    *)
(* command is only queued while no change is running (pc = "idle").         *)
(* It cannot do anything else while it closes a stream (closing # 0).       *)
At(p) == c.pc = p /\ c.closing = 0

(* A command by id, such as a volume: the number is looked up when it is    *)
(* queued.                                                                  *)
DSet == /\ At("idle") /\ n.cmd < MaxCmd /\ ~Full
        /\ \E i \in DOMAIN c.tab : q' = Push(Cmd("vol", i, Who(c.tab[i])))
        /\ n' = [n EXCEPT !.cmd = @ + 1]
        /\ UNCHANGED <<c, a, h, d, want, bad>>
DRec == /\ At("idle") /\ n.rec < MaxRec /\ ~Full
        /\ \E i \in DOMAIN c.tab :
             /\ q' = Push(Cmd("rec", i, Who(c.tab[i])))
             /\ want' = Who(c.tab[i])
        /\ n' = [n EXCEPT !.rec = @ + 1]
        /\ UNCHANGED <<c, a, h, d, bad>>

(* The driver is back, or the lost streams are closed. Before any other     *)
(* request, the inputs that were turned on or off meanwhile are applied to  *)
(* it: first those that are off, then the scene that waits, then those that *)
(* are on (root ADR 0287).                                                  *)
Synced(x) == [x EXCEPT !.keep = {}, !.pc = IF SyncRule = "none" THEN "idle" ELSE "syncOff",
                       !.pend = IF SyncRule \in {"oldId", "oldIx"}
                                THEN {<<c.tab[i].id, i>> : i \in OnDiff} ELSE {}]
(* A lost device (root ADR 0259): first it is a fault although it is still   *)
(* open, a little later it is closed on its own. When it is back, it alone   *)
(* is opened again (CReopen).                                               *)
LostAt(r) == CHOOSE i \in DOMAIN c.drv : c.drv[i] = r
LostNew == {r \in d.lost : c.tab[LostAt(r)].id \notin c.faults}
CLossSeen == /\ At("idle") /\ ~Recovering /\ LostNew # {}
             /\ c' = [c EXCEPT !.faults = @ \cup {c.tab[LostAt(Pick(LostNew))].id}]
             /\ UNCHANGED <<a, q, h, d, n, want, bad>>
CLoss == /\ At("idle") /\ ~Recovering /\ d.lost \ LostNew # {}
         /\ LET r == Pick(d.lost \ LostNew) IN
            /\ c' = LET x == [c EXCEPT !.closing = r, !.drv[LostAt(r)] = 0] IN
                    IF d.lost = {r} THEN Synced(x) ELSE x
            /\ d' = [d EXCEPT !.open = @ \ {r}, !.lost = @ \ {r}]
         /\ UNCHANGED <<a, q, h, n, want, bad>>

WithInc(g) == [i \in DOMAIN g |->
                 [id |-> g[i].id, dev |-> g[i].dev, on |-> g[i].on,
                  inc |-> LET j == IxId(c.tab, g[i].id) IN
                          IF j = 0 THEN n.chg + 1 ELSE c.tab[j].inc]]
ChangedOn(goal) == SelectSeq(goal, LAMBDA e : LET j == IxId(c.tab, e.id) IN
                                              j # 0 /\ c.tab[j].on # e.on)
SetCmds(ch) == [i \in DOMAIN ch |-> SetCmd(IxId(c.tab, ch[i].id), ch[i])]
IdsOn(s, o) == {s[i].id : i \in {i \in DOMAIN s : s[i].on = o}}
(* What is kept of a change that is refused. An input in s that g removes    *)
(* counts as turned off; the removal itself is refused with the rest.       *)
GoneIds(s, g) == Ids(s) \ Ids(g)
OffIds(s, g) == IF SplitRule = "none" THEN {}
                ELSE IdsOn(g, FALSE) \cup (IF GoneRule = "off" THEN GoneIds(s, g) ELSE {})
OffOnly(s, g) == [i \in DOMAIN s |-> IF s[i].id \in OffIds(s, g)
                                     THEN [s[i] EXCEPT !.on = FALSE] ELSE s[i]]
StopsOf(g) == LET s == SelectSeq(c.tab, LAMBDA e : e.on /\ e.id \in OffIds(c.tab, g)) IN
              [i \in DOMAIN s |-> [s[i] EXCEPT !.on = FALSE]]
Offs(ch) == IF SplitRule = "none" THEN <<>> ELSE SelectSeq(ch, LAMBDA e : ~e.on)
(* The places are counted before anything is queued. *)
Fits(ch) == \/ Len(q.cmd) + Len(ch) <= Usable
            \/ IdsOn(ch, TRUE) = {} /\ Len(q.cmd) + Len(ch) <= CmdCap
(* The scene that waits (root ADR 0287). There is at most one. older: a     *)
(* newer scene was received; carried: it waited when a recovery began.      *)
NoScene(x) == [x EXCEPT !.scene = <<>>, !.over = <<>>, !.older = FALSE, !.carried = FALSE]
Hold(x, g) ==
  IF NewScene = "keepOld" /\ x.scene # <<>> THEN [x EXCEPT !.older = TRUE]
  ELSE [x EXCEPT !.scene = g, !.over = IF SceneRule = "diff" THEN c.tab ELSE <<>>,
                 !.older = FALSE, !.carried = FALSE]
(* Every accepted change from s to g is laid over the scene that waits, item *)
(* by item, also when it restores an old value.                             *)
Entry(s, id) == s[IxId(s, id)]
Laid(scene, s, g) ==
  LET Has(x, id) == id \in Ids(x)
      Item(id) ==
        LET p == Entry(s, id)
            e == Entry(g, id)
            w == Entry(scene, id) IN
        IF Has(s, id) /\ Has(g, id)
        THEN E(id, IF p.dev # e.dev THEN e.dev ELSE w.dev, IF p.on # e.on THEN e.on ELSE w.on)
        ELSE IF Has(g, id) THEN E(id, e.dev, e.on) ELSE w
      Stays(id) == IF Has(g, id) THEN Has(scene, id) \/ ~Has(s, id)
                   ELSE Has(scene, id) /\ ~Has(s, id)
      ids == SelectSeq(<<1, 2, 3>>, Stays) IN
  [i \in DOMAIN ids |-> Item(ids[i])]
(* x is the control thread after a change from s was accepted. *)
Later(x, s, rules) ==
  IF x.scene = <<>> THEN x
  ELSE [x EXCEPT !.scene = IF SceneRule \in rules THEN Laid(@, s, x.tab) ELSE @,
          !.off = {id \in @ \cup IdsOn(x.tab, FALSE) :
                     /\ id \in IdsOn(x.tab, FALSE)
                     /\ id \in @ \/ id \notin Ids(s) \/ Entry(s, id).on}]
(* The end of a change. A scene that took effect replaces the one that      *)
(* waits; any other change is laid over it.                                 *)
End(x) == IF c.asScene
          THEN IF NewScene = "keepOld" /\ x.scene # <<>>
               THEN [x EXCEPT !.asScene = FALSE, !.older = TRUE]
               ELSE [NoScene(x) EXCEPT !.asScene = FALSE]
          ELSE Later(x, c.prev, {"merge"})

(* A change during a recovery. If numbers would move, or places are missing, *)
(* only its OFFs are accepted. The rest of a scene waits; only the last one *)
(* does.                                                                    *)
(* An OFF or ON that is accepted is queued, but there is no driver yet to   *)
(* open or close the device.                                                *)
(* "table": the id table is renewed although the graph keeps its numbers.   *)
Accept(base, ch, res, tab) ==
  /\ q' = [q EXCEPT !.cmd = @ \o SetCmds(ch)]
  /\ LET x == [base EXCEPT !.res = res, !.tab = tab] IN
     \/ c' = IF x.scene = <<>> THEN [x EXCEPT !.off = (@ \ IdsOn(ch, TRUE)) \cup IdsOn(ch, FALSE)]
             ELSE Later(x, c.tab, {"merge", "early"})
     \/ /\ x.scene # <<>> /\ res = "ok"          \* a newer scene took effect
        /\ c' = IF NewScene = "keepOld" THEN [x EXCEPT !.older = TRUE]
                ELSE [NoScene(x) EXCEPT !.off = @ \ IdsOn(tab, TRUE)]
SceneOffs(g) == IF SceneStops = "none" \/ ~Fits(StopsOf(g)) THEN <<>> ELSE StopsOf(g)
CDuring ==
  /\ At("idle") /\ n.chg < MaxChg /\ Held
  /\ \E g \in Goals :
       LET goal == WithInc(g)
           ch == ChangedOn(goal)
           same == Shape(goal) = Shape(c.tab)
           base == [c EXCEPT !.prev = c.tab, !.goal = goal] IN
       /\ g # Plain(c.tab)
       /\ IF ~same /\ RecoverRule = "table"
          THEN c' = [base EXCEPT !.res = "ok", !.tab = goal] /\ UNCHANGED q
          ELSE IF same /\ Fits(ch) THEN Accept(base, ch, "ok", goal)
          ELSE \/ LET off == IF Fits(StopsOf(goal)) THEN StopsOf(goal) ELSE <<>> IN
                  Accept(base, off, IF same THEN "full" ELSE "refused",
                         IF off = <<>> THEN c.tab ELSE OffOnly(c.tab, goal))
               \/ LET off == SceneOffs(goal) IN
                  /\ q' = [q EXCEPT !.cmd = @ \o SetCmds(off)]
                  /\ c' = Hold([base EXCEPT !.res = "waits",
                                 !.tab = IF off = <<>> THEN @ ELSE OffOnly(@, goal),
                                 !.off = (@ \ IdsOn(g, TRUE)) \cup IdsOn(off, FALSE)], g)
  /\ n' = [n EXCEPT !.chg = @ + 1]
  /\ UNCHANGED <<a, h, d, want, bad>>

(* Without places a change is not made, except for its OFFs (CLive). *)
NoRoom(x) == [x EXCEPT !.pc = "live", !.res = "full", !.todo = StopsOf(x.goal)]
(* Starts a change. "live": only inputs are turned on or off. *)
Begun(goal, kind, after) ==
  LET live == kind = "swap" /\ Shape(goal) = Shape(c.tab)
      x == [c EXCEPT
     !.pc = IF live THEN "live" ELSE IF kind = "swap" THEN "room" ELSE "stop",
     !.after = after, !.prev = c.tab, !.goal = goal, !.waits = WaitsToClose,
     !.res = "none",
     !.why = IF kind = "swap" THEN "none" ELSE "direct",
     !.tab = IF TabRule = "early" THEN goal ELSE @,
     !.keep = {c.drv[i] : i \in {m \in DOMAIN c.drv \cap DOMAIN c.tab :
                 LET j == IxKept(goal, c.tab[m]) IN
                 j # 0 /\ goal[j].on}} \ {0},
     !.todo = IF live THEN ChangedOn(goal) ELSE <<>>, !.k = 0, !.new = 0, !.old = 0] IN
  IF live /\ LiveRule = "count" /\ ~Fits(ChangedOn(goal)) THEN NoRoom(x) ELSE x
(* The places a scene needs. *)
Need(goal) ==
  LET gone == SelectSeq(c.tab, LAMBDA e : IxKept(goal, e) = 0)
      ch == SelectSeq(goal, LAMBDA e : LET j == IxKept(c.tab, e) IN j # 0 /\ c.tab[j].on # e.on)
      sets == IF IdsOn(ch, TRUE) = {} THEN 0 ELSE Len(ch)
      first == IF Shape(goal) = Shape(c.tab) THEN sets ELSE Len(gone) + 1 + Len(ch) IN
  first
Room(k) == k = 0 \/ Len(q.cmd) + k <= Usable
(* Without places the OFFs of a scene are made at once (CLive) and the rest *)
(* waits; if even an empty queue has too few, the rest is discarded.        *)
(* x is c without the scene that is tried.        *)
SceneStep(x, g, kind, after) ==
  LET goal == WithInc(g)
      need == Need(goal)
      off == SceneOffs(goal)
      told == [x EXCEPT !.pc = IF off = <<>> THEN after ELSE "live", !.todo = off,
                        !.after = after, !.keep = {}, !.prev = c.tab, !.goal = goal] IN
  IF kind = "swap" /\ need > Usable THEN [told EXCEPT !.res = "dropped"]
  ELSE IF kind = "swap" /\ ~Room(need) THEN Hold([told EXCEPT !.res = "waits"], g)
  ELSE LET y == Begun(goal, kind, after) IN
       [y EXCEPT !.asScene = TRUE, !.scene = x.scene, !.over = x.over, !.older = x.older,
                 !.carried = x.carried, !.off = x.off]
CBegin ==
  /\ At("idle") /\ n.chg < MaxChg /\ ~Held
  /\ \E g \in Goals, kind \in Kinds :
       /\ g # Plain(c.tab)
       /\ LET x == IF c.scene = <<>> THEN [c EXCEPT !.off = {}] ELSE c IN
          \/ c' = [Begun(WithInc(g), kind, "idle") EXCEPT !.off = x.off]
          \/ /\ OutScene
             /\ c' = SceneStep([x EXCEPT !.off = @ \ IdsOn(g, TRUE)], g, kind, "idle")
  /\ n' = [n EXCEPT !.chg = @ + 1]
  /\ UNCHANGED <<a, q, h, d, want, bad>>

(* A newer scene that is the same as the configuration changes nothing, but *)
(* it replaces the one that waits.                                          *)
CSame ==
  /\ At("idle") /\ n.chg < MaxChg /\ c.scene # <<>> /\ (OutScene \/ Held)
  /\ Plain(c.tab) \in Goals
  /\ c' = IF NewScene = "keepOld" THEN [c EXCEPT !.older = TRUE] ELSE NoScene(c)
  /\ n' = [n EXCEPT !.chg = @ + 1]
  /\ UNCHANGED <<a, q, h, d, want, bad>>

(* When a loss is met on the way, only the commands and the configuration   *)
(* go on. The devices follow in Synced, after the lost streams are closed.  *)
Leave == WaitsToClose /\ TouchRule = "leave"
Touched == If(WaitsToClose, "touched-lost")
(* Turning input i of the driver on or off; base is c with the other changes. *)
RingOf(i) == Obj(a.cur).ents[i].ring
Toggle(base, i, id, on) ==
  LET r == c.drv[i] IN
  IF Leave THEN c' = base /\ UNCHANGED <<d, bad>>
  ELSE IF ~on
  THEN /\ c' = [base EXCEPT !.drv[i] = 0, !.closing = r, !.faults = @ \ {id}]
       /\ d' = [d EXCEPT !.open = @ \ {r}, !.lost = @ \ {r}, !.broken = @ \ {id}]
       /\ Note(If(r \in c.keep, "kept-closed") \cup Touched)
  ELSE IF r # 0 THEN c' = base /\ UNCHANGED <<d, bad>>
  ELSE \/ /\ c' = [base EXCEPT !.drv[i] = RingOf(i), !.faults = @ \ {id}]
          /\ d' = [d EXCEPT !.open = @ \cup {RingOf(i)}, !.broken = @ \ {id}]
          /\ Note(If(RingOf(i) \in d.open, "opened-twice") \cup Touched)
       \/ /\ c' = [base EXCEPT !.faults = @ \cup {id}]
          /\ d' = [d EXCEPT !.broken = @ \cup {id}] /\ UNCHANGED bad

CReopen == /\ At("idle") /\ ~Held /\ n.reop < MaxReop
           /\ \E i \in DOMAIN c.tab :
                /\ c.tab[i].on /\ c.drv[i] = 0 /\ c.tab[i].id \in c.faults
                /\ Toggle(c, i, c.tab[i].id, TRUE)
           /\ n' = [n EXCEPT !.reop = @ + 1]
           /\ UNCHANGED <<a, q, h, want>>

(* A change that only turns inputs on or off, and the OFFs of a change that  *)
(* found no places: first the driver, then the commands, then the           *)
(* configuration. "today": the places are not counted first. If the queue   *)
(* is full after the driver was changed, the configuration stays as it was. *)
CLive == /\ At("live")
         /\ IF c.todo = <<>> THEN c' = [c EXCEPT !.pc = "liveCmd"] /\ UNCHANGED <<d, bad>>
            ELSE LET e == Head(c.todo) IN
                 Toggle([c EXCEPT !.todo = Tail(@)], IxId(c.tab, e.id), e.id, e.on)
         /\ UNCHANGED <<a, q, h, n, want>>
CLiveCmd == /\ At("liveCmd")
            /\ LET part == c.res \in {"full", "waits", "dropped"}
                   ch == IF part THEN StopsOf(c.goal) ELSE ChangedOn(c.goal) IN
               IF ~Fits(ch)
               THEN c' = End([c EXCEPT !.pc = c.after, !.res = "error"]) /\ UNCHANGED q
               ELSE /\ q' = [q EXCEPT !.cmd = @ \o SetCmds(ch)]
                    /\ c' = End([c EXCEPT !.pc = c.after, !.res = IF part THEN @ ELSE "ok",
                                      !.tab = IF part THEN OffOnly(@, c.goal) ELSE c.goal])
            /\ UNCHANGED <<a, h, d, n, want, bad>>

(* 1. The control thread is the only producer and handles one request at a  *)
(* time, so the free places seen here can only grow until it uses them.     *)
Rest6 == IF RoomRule = "all" THEN Len(Turned) ELSE 0
CRoom == /\ At("room")
         /\ c' = IF FullRule = "reserve" /\ Len(q.cmd) + Len(Gone) + 1 + Rest6 > Usable
                 THEN NoRoom(c)
                 ELSE [c EXCEPT !.pc = "make"]
         /\ UNCHANGED <<a, q, h, d, n, want, bad>>

(* Make the new state.    A kept input has ring 0 until its ring is moved.  *)
NewRing(g, i, keepRing(_)) ==
  IF keepRing(i) THEN 0
  ELSE Len(h.ring) + Cardinality({j \in 1..i : ~keepRing(j)})
MakeObj(g, keepRing(_)) ==
  [alive |-> TRUE, born |-> a.epoch,
   ents |-> [i \in DOMAIN g |->
     [id |-> g[i].id, dev |-> g[i].dev, inc |-> g[i].inc,
      ring |-> NewRing(g, i, keepRing), mute |-> 0, on |-> g[i].on,
      from |-> IF keepRing(i) THEN IxKept(c.prev, g[i]) ELSE 0]]]
AddRings(rs, g, keepRing(_)) ==
  LET k == Cardinality({j \in DOMAIN g : ~keepRing(j)}) IN
  [r \in 1..(Len(rs) + k) |-> IF r <= Len(rs) THEN rs[r] ELSE TRUE]

CMake == /\ At("make")
         /\ \/ /\ LET K(i) == IxKept(c.prev, c.goal[i]) # 0 IN
                  h' = [obj  |-> Append(h.obj, MakeObj(c.goal, K)),
                        ring |-> AddRings(h.ring, c.goal, K)]
               /\ c' = [c EXCEPT !.pc = "mute", !.new = Len(h.obj) + 1, !.todo = Gone]
            \/ c' = [c EXCEPT !.pc = c.after, !.res = "unmade", !.asScene = FALSE] /\ UNCHANGED h
         /\ UNCHANGED <<a, q, d, n, want, bad>>

(* A place is missing: only if CRoom did not look. The mutes that were      *)
(* queued stay, because there is no place to undo them either.              *)
NoPlace == c' = [c EXCEPT !.pc = "noPlace"]
CNoPlace == /\ At("noPlace")
            /\ IF c.new = 0 THEN UNCHANGED <<h, bad>>
               ELSE h' = Freed(h, c.new) /\ Note(FreeBad(c.new))
            /\ c' = [c EXCEPT !.pc = c.after, !.res = "full", !.new = 0, !.asScene = FALSE]
            /\ UNCHANGED <<a, q, d, n, want>>

(* 2. Mute each input that goes away. The last command carries the serial   *)
(* number of the change, which the audio thread writes back once every      *)
(* volume is 0. "each": every command carries it.                           *)
CMute == /\ At("mute")
         /\ IF c.todo = <<>>
            THEN c' = [c EXCEPT !.pc = IF Gone = <<>> \/ AckRule = "none"
                                       THEN "pushPay" ELSE "muteWait"] /\ UNCHANGED q
            ELSE IF Full THEN NoPlace /\ UNCHANGED q
            ELSE LET x == Head(c.todo)
                     last == Tail(c.todo) = <<>> IN
                 /\ q' = Push([Cmd("mute", IxId(c.tab, x.id), Who(x)) EXCEPT
                                 !.ser = IF last \/ AckRule = "each" THEN n.chg ELSE 0])
                 /\ c' = [c EXCEPT !.todo = Tail(@)]
         /\ UNCHANGED <<a, h, d, n, want, bad>>
Acked == IF AckRule = "any" THEN a.ack # 0 ELSE a.ack = n.chg
CMuteWait == /\ At("muteWait") /\ Acked
             /\ c' = [c EXCEPT !.pc = "pushPay"]
             /\ UNCHANGED <<a, q, h, d, n, want, bad>>

(* 3. Queue the contents, then the command that uses them. Only the audio   *)
(* thread may pop the contents, so they cannot be taken back.               *)
CPushPay == /\ At("pushPay")
            /\ q' = [q EXCEPT !.pay = Append(@, c.new)]
            /\ c' = [c EXCEPT !.pc = "pushTok", !.new = 0]
            /\ UNCHANGED <<a, h, d, n, want, bad>>
CPushTok == /\ At("pushTok")
            /\ IF Full THEN NoPlace /\ UNCHANGED q
               ELSE /\ q' = Push(Cmd("swap", 0, None))
                    /\ c' = [c EXCEPT
                         !.pc = IF c.inflight + 1 < InFlight THEN "idle" ELSE "wait",
                         !.inflight = @ + 1,
                         !.tab = IF TabRule = "late" THEN @ ELSE Inter]
            /\ UNCHANGED <<a, h, d, n, want, bad>>

CWait == /\ At("wait") /\ q.ret # <<>>
         /\ q' = [q EXCEPT !.ret = Tail(@)]
         /\ c' = [c EXCEPT !.pc = "reindex", !.old = Head(q.ret), !.inflight = @ - 1,
                           !.todo = IF RestRule = "skip" THEN <<>> ELSE Turned]
         /\ UNCHANGED <<a, h, d, n, want, bad>>
(* One limit for both waits. It may pass at any time: the audio thread may  *)
(* be slow or stopped.                                                      *)
CTimeout == /\ Timeout
            /\ \/ At("wait") /\ q.ret = <<>>
               \/ At("muteWait") /\ ~Acked
            /\ c' = [c EXCEPT !.pc = "stop", !.why = "timeout"]
            /\ UNCHANGED <<a, q, h, d, n, want, bad>>

(* 4. The arrays of the driver follow the new numbers. *)
CReindex ==
  /\ At("reindex")
  /\ c' = [c EXCEPT
       !.pc = IF FreeRule = "freeFirst" THEN "free" ELSE "close",
       !.drv = [i \in DOMAIN c.goal |->
                  LET j == IF Reindex THEN IxKept(c.prev, c.goal[i]) ELSE i IN
                  IF j \in DOMAIN c.drv THEN c.drv[j] ELSE 0],
       !.says = IF AddedRule = "off" THEN {}
                ELSE {e.id : e \in {x \in Range(c.goal) : x.on /\ IxKept(c.prev, x) = 0}},
       !.close = {c.drv[j] : j \in {m \in DOMAIN c.prev \cap DOMAIN c.drv :
                                      IxKept(c.goal, c.prev[m]) = 0}} \ {0},
       !.faults = {id \in @ : LET j == IxId(c.prev, id) IN
                              j # 0 /\ IxKept(c.goal, c.prev[j]) # 0}]
  /\ d' = [d EXCEPT !.broken = {id \in @ : LET j == IxId(c.prev, id) IN
                                       j # 0 /\ IxKept(c.goal, c.prev[j]) # 0}]
  /\ UNCHANGED <<a, q, h, n, want, bad>>

(* Closing a stream: no callback starts any more, then the running one ends. *)
CJoin == /\ c.closing # 0 /\ d.cb # c.closing
         /\ c' = [c EXCEPT !.closing = 0]
         /\ UNCHANGED <<a, q, h, d, n, want, bad>>

(* 5. Close the old devices, then free the old state. *)
CClose == /\ At("close")
          /\ IF c.close = {}
             THEN /\ c' = [c EXCEPT !.pc = IF FreeRule = "freeFirst" THEN "rest" ELSE "free"]
                  /\ UNCHANGED <<d, bad>>
             ELSE LET r == Pick(c.close) IN
                  /\ c' = [c EXCEPT !.closing = r, !.close = @ \ {r}]
                  /\ d' = [d EXCEPT !.open = @ \ {r}, !.lost = @ \ {r}]
                  /\ Note(If(r \in c.keep, "kept-closed"))
          /\ UNCHANGED <<a, q, h, n, want>>
CFree == /\ At("free")
         /\ h' = Freed(h, c.old) /\ Note(FreeBad(c.old))
         /\ c' = [c EXCEPT !.pc = IF FreeRule = "freeFirst" THEN "close" ELSE "rest", !.old = 0]
         /\ UNCHANGED <<a, q, d, n, want>>

(* 6. The rest of the change: turn inputs on or off. CRoom has counted the  *)
(* places. A failure for another reason does not undo the swap, and the new *)
(* devices are still opened. tab follows what took effect.                  *)
CRest == /\ At("rest")
         /\ IF c.todo = <<>> THEN c' = [c EXCEPT !.pc = "open", !.k = 1] /\ UNCHANGED <<q, bad>>
            ELSE IF ~Fits(c.todo)
            THEN /\ c' = [c EXCEPT !.todo = Offs(@), !.res = "error"]
                 /\ Note({"late-shortage"}) /\ UNCHANGED q
            ELSE LET e == Head(c.todo) IN
                 \/ /\ q' = Push(SetCmd(IxId(c.tab, e.id), e))
                    /\ c' = [c EXCEPT !.pc = "restDrv"] /\ UNCHANGED bad
                 \/ /\ RestFail /\ e.on
                    /\ c' = [c EXCEPT !.todo = Tail(@), !.res = "error"] /\ UNCHANGED <<q, bad>>
         /\ UNCHANGED <<a, h, d, n, want>>
(* Opening the device of input i, and a device that cannot open. *)
OpensD(i) == LET r == Obj(a.cur).ents[i].ring IN
             /\ d' = [d EXCEPT !.open = @ \cup {r}, !.broken = @ \ {c.goal[i].id}]
             /\ Note(If(r \in d.open, "opened-twice")
                     \cup IF c.pc = "open" THEN Touched ELSE {})
FailsD(i) == d' = [d EXCEPT !.broken = @ \cup {c.goal[i].id}] /\ UNCHANGED bad
CRestDrv ==
  /\ At("restDrv")
  /\ LET i == IxId(c.goal, Head(c.todo).id)
         id == c.goal[i].id IN
     Toggle([c EXCEPT !.pc = "rest", !.todo = Tail(@),
                      !.tab = [j \in DOMAIN @ |-> IF @[j].id = id
                                 THEN [@[j] EXCEPT !.on = c.goal[i].on] ELSE @[j]]],
            i, id, c.goal[i].on)
  /\ UNCHANGED <<a, q, h, n, want>>

(* 7. Open the devices that were added. The last step ends a change. *)
MustOpen(i) == c.goal[i].on /\ c.drv[i] = 0
Opened(i) == c' = [c EXCEPT !.k = @ + 1, !.drv[i] = RingOf(i), !.says = @ \ {c.goal[i].id}] /\ OpensD(i)
NotOpened(i, pc, ids) ==
  /\ c' = [c EXCEPT !.k = @ + 1, !.faults = @ \cup ids, !.says = @ \ {c.goal[i].id},
                    !.pc = pc, !.why = IF pc = "stop" THEN "open" ELSE @]
  /\ FailsD(i)
COpen ==
  /\ At("open")
  /\ IF c.k > Len(c.goal)
     THEN /\ c' = End([c EXCEPT !.pc = c.after, !.res = IF @ = "error" THEN @ ELSE "ok",
                 !.tab = IF TabRule = "late" \/ (c.res = "error" /\ ErrTab = "goal")
                         THEN c.goal ELSE @])
          /\ UNCHANGED <<d, bad>>
     ELSE IF ~MustOpen(c.k) \/ IxKept(c.prev, c.goal[c.k]) # 0 \/ Leave
     THEN c' = [c EXCEPT !.k = @ + 1] /\ UNCHANGED <<d, bad>>
     ELSE \/ Opened(c.k)
          \/ NotOpened(c.k, IF OpenFailRule = "stop" THEN "stop" ELSE "open",
                       IF OpenFailRule = "all" THEN Ids(c.goal) ELSE {c.goal[c.k].id})
  /\ UNCHANGED <<a, q, h, n, want>>

(* The fallback, and a change that needs a rebuild. *)
CStop == /\ At("stop")
         /\ a' = [a EXCEPT !.out = "stopping"] /\ c' = [c EXCEPT !.pc = "stopped", !.keep = {}]
         /\ UNCHANGED <<q, h, d, n, want, bad>>
CStopped == /\ At("stopped") /\ (JoinOnStop => a.pc = "idle")
            /\ a' = [a EXCEPT !.out = "stopped", !.epoch = @ + 1]
            /\ c' = [c EXCEPT !.pc = "stopIn"]
            /\ UNCHANGED <<q, h, d, n, want, bad>>
CStopIn == /\ At("stopIn")
           /\ IF d.open = {} THEN c' = [c EXCEPT !.pc = "drain"] /\ UNCHANGED d
              ELSE LET r == Pick(d.open) IN
                   /\ c' = [c EXCEPT !.closing = r]
                   /\ d' = [d EXCEPT !.open = @ \ {r}, !.lost = @ \ {r}]
           /\ UNCHANGED <<a, q, h, n, want, bad>>

(* Applying a command by number to the graph in use. *)
Hits(x) == /\ x.i \in DOMAIN Obj(a.cur).ents
           /\ Who(Obj(a.cur).ents[x.i]) = x.who
Applied(x) ==
  /\ Note(If(~Hits(x), "wrong-target") \cup If(~Obj(a.cur).alive, "use-after-free"))
  /\ h' = IF x.k = "mute" /\ x.i \in DOMAIN Obj(a.cur).ents
          THEN [h EXCEPT !.obj[a.cur].ents[x.i].mute = 1]
          ELSE IF x.k = "set" /\ x.i \in DOMAIN Obj(a.cur).ents
          THEN [h EXCEPT !.obj[a.cur].ents[x.i].on = x.on] ELSE h
After(x) == [a EXCEPT !.rec = IF x.k = "rec" THEN x.i ELSE @,
                      !.ser = IF x.ser # 0 THEN x.ser ELSE @]

(* "all": the commands left are applied to the stopped graph, whose numbers *)
(* they use; the command of the swap and its contents are discarded.        *)
CDrain ==
  /\ At("drain")
  /\ IF AfterStop \in {"none", "payload"} \/ q.cmd = <<>>
     THEN c' = [c EXCEPT !.pc = "dropPay"] /\ UNCHANGED <<a, q, h, bad>>
     ELSE LET x == Head(q.cmd) IN
          IF x.k = "swap"
          THEN IF AfterStop = "token"
               THEN c' = [c EXCEPT !.pc = "dropPay"] /\ UNCHANGED <<a, q, h, bad>>
               ELSE q' = [q EXCEPT !.cmd = Tail(@)] /\ UNCHANGED <<c, a, h, bad>>
          ELSE /\ Applied(x) /\ a' = After(x)
               /\ q' = [q EXCEPT !.cmd = Tail(@)] /\ UNCHANGED c
  /\ UNCHANGED <<d, n, want>>
CDropPay == /\ At("dropPay")
            /\ IF AfterStop = "none" \/ q.pay = <<>>
               THEN c' = [c EXCEPT !.pc = "dropRet"] /\ UNCHANGED <<q, h, bad>>
               ELSE /\ h' = Freed(h, Head(q.pay)) /\ Note(FreeBad(Head(q.pay)))
                    /\ q' = [q EXCEPT !.pay = Tail(@)] /\ UNCHANGED c
            /\ UNCHANGED <<a, d, n, want>>
CDropRet == /\ At("dropRet")
            /\ IF q.ret = <<>>
               THEN c' = [c EXCEPT !.pc = "dropNew", !.inflight = 0] /\ UNCHANGED <<q, h, bad>>
               ELSE /\ h' = Freed(h, Head(q.ret)) /\ Note(FreeBad(Head(q.ret)))
                    /\ q' = [q EXCEPT !.ret = Tail(@)] /\ UNCHANGED c
            /\ UNCHANGED <<a, d, n, want>>

(* The limit passed while the mute was awaited: the state was never queued. *)
CDropNew == /\ At("dropNew")
            /\ IF c.new = 0 \/ ~DropNew THEN UNCHANGED <<h, bad>>
               ELSE h' = Freed(h, c.new) /\ Note(FreeBad(c.new))
            /\ c' = [c EXCEPT !.pc = "rebuild", !.new = 0]
            /\ UNCHANGED <<a, q, d, n, want>>

(* Where the recorded input is in the new entries g. The swap and the       *)
(* rebuild look at the ids of the graph in use, not at the plan.            *)
RecById(old, g) == IF a.rec \in DOMAIN old THEN IxId(g, old[a.rec].id) ELSE 0
CRebuild ==
  /\ At("rebuild")
  /\ LET K(i) == FALSE
         f == Freed(h, a.cur) IN
     /\ h' = [obj  |-> Append(f.obj, MakeObj(c.goal, K)),
              ring |-> AddRings(f.ring, c.goal, K)]
     /\ Note(FreeBad(a.cur))
     /\ a' = [a EXCEPT !.cur = Len(h.obj) + 1, !.ser = 0,
                !.rec = CASE RecRule = "byId"  -> RecById(Obj(a.cur).ents, c.goal)
                          [] RecRule = "plan"  -> RecById(c.prev, c.goal)
                          [] RecRule = "index" -> @]
     /\ c' = [c EXCEPT !.pc = "start", !.tab = c.goal, !.faults = {},
                       !.drv = [i \in DOMAIN c.goal |-> 0], !.old = 0, !.close = {}]
  /\ d' = [d EXCEPT !.broken = {}]
  /\ UNCHANGED <<q, n, want>>
CStart == /\ At("start")
          /\ a' = [a EXCEPT !.out = "run"] /\ c' = [c EXCEPT !.pc = "startIn", !.k = 1]
          /\ UNCHANGED <<q, h, d, n, want, bad>>
CStartIn ==
  /\ At("startIn")
  /\ IF c.k > Len(c.goal)
     THEN c' = End([c EXCEPT !.pc = c.after, !.res = "rebuilt"]) /\ UNCHANGED <<d, bad>>
     ELSE IF ~MustOpen(c.k) THEN c' = [c EXCEPT !.k = @ + 1] /\ UNCHANGED <<d, bad>>
     ELSE Opened(c.k) \/ NotOpened(c.k, "startIn", {c.goal[c.k].id})
  /\ UNCHANGED <<a, q, h, n, want>>

SyncOne(i) == Toggle(c, i, c.tab[i].id, c.tab[i].on)
(* Another loss: once more after it is closed. *)
CSyncStop == /\ c.pc \in {"syncOff", "syncScene", "syncOn"} /\ c.closing = 0 /\ Leave
             /\ c' = [c EXCEPT !.pc = "idle", !.after = "idle", !.pend = {}]
             /\ UNCHANGED <<a, q, h, d, n, want, bad>>
CSyncOff ==
  /\ At("syncOff") /\ ~Leave
  /\ IF OffDiff = {} \/ SyncRule = "offLast"
     THEN c' = [c EXCEPT !.pc = "syncScene"] /\ UNCHANGED <<d, bad>>
     ELSE SyncOne(Pick(OffDiff))
  /\ UNCHANGED <<a, q, h, n, want>>
(* "diff": the changes after the scene are found by comparing the           *)
(* configuration with the one the scene was received over.                  *)
Scene == IF SceneRule # "diff" THEN c.scene ELSE
  [i \in DOMAIN c.scene |-> LET j == IxId(c.tab, c.scene[i].id)
         o == IxId(c.over, c.scene[i].id) IN
     IF j # 0 /\ o # 0 /\ c.tab[j].on # c.over[o].on
     THEN [c.scene[i] EXCEPT !.on = c.tab[j].on] ELSE c.scene[i]]
CSyncScene ==
  /\ At("syncScene") /\ ~Leave
  /\ IF c.scene = <<>> \/ Scene = Plain(c.tab)
     THEN c' = [NoScene(c) EXCEPT !.pc = "syncOn"] /\ UNCHANGED n
     ELSE /\ \E kind \in Kinds : c' = SceneStep(NoScene(c), Scene, kind, "syncOn")
          /\ n' = IF c'.asScene THEN [n EXCEPT !.chg = @ + 1] ELSE n
  /\ UNCHANGED <<a, q, h, d, want, bad>>
(* From the next round of the main loop: as soon as there are places. *)
CRetry ==
  /\ RetryRule = "room" /\ At("idle") /\ ~Held /\ c.scene # <<>>
  /\ IF Scene = Plain(c.tab) THEN c' = NoScene(c) /\ UNCHANGED n
     ELSE /\ \E kind \in Kinds :
               /\ kind = "swap" => LET need == Need(WithInc(Scene)) IN
                                    need > Usable \/ Room(need)
               /\ c' = SceneStep(NoScene(c), Scene, kind, "idle")
          /\ n' = IF c'.asScene THEN [n EXCEPT !.chg = @ + 1] ELSE n
  /\ UNCHANGED <<a, q, h, d, want, bad>>
(* The scene may have moved the numbers, turned the input off, or rebuilt   *)
(* all. "oldId", "oldIx": the inputs found before the scene are turned on,  *)
(* by their id or by their old number.                                      *)
CSyncOn ==
  /\ At("syncOn") /\ ~Leave
  /\ IF c.pend # {}
     THEN LET p == CHOOSE p \in c.pend : \A x \in c.pend : p[1] <= x[1]
              i == IF SyncRule = "oldId" THEN IxId(c.tab, p[1]) ELSE p[2]
              base == [c EXCEPT !.pend = @ \ {p}] IN
          IF i \notin DOMAIN c.drv THEN c' = base /\ UNCHANGED <<d, bad>>
          ELSE Toggle(base, i, c.tab[i].id, TRUE)
     ELSE IF OffDiff \cup OnDiff = {} \/ SyncRule \in {"oldId", "oldIx"}
     THEN c' = [c EXCEPT !.pc = "idle", !.after = "idle"] /\ UNCHANGED <<d, bad>>
     ELSE SyncOne(Pick(OffDiff \cup OnDiff))
  /\ UNCHANGED <<a, q, h, n, want>>

Change == CRoom \/ CMake \/ CMute \/ CMuteWait \/ CNoPlace \/ CPushPay \/ CPushTok
          \/ CWait \/ CTimeout
          \/ CReindex \/ CClose \/ CFree \/ CRest \/ CRestDrv \/ COpen \/ CJoin
          \/ CStop \/ CStopped \/ CStopIn \/ CDrain \/ CDropPay \/ CDropRet \/ CDropNew
          \/ CRebuild \/ CStart \/ CStartIn \/ CLive \/ CLiveCmd
          \/ CSyncStop \/ CSyncOff \/ CSyncScene \/ CSyncOn
Request == CSame \/ DSet \/ DRec \/ CLossSeen \/ CLoss \/ CReopen \/ CBegin \/ CDuring

---------------------------------------------------------------------------
(* Recovery. The control thread gives the driver to another thread, which   *)
(* restarts it with the same graph, the same numbers and a copy of the      *)
(* configuration, and gets it back. drv and faults belong to the driver.    *)
W(p) == d.w.pc = p /\ d.w.closing = 0
CRecover == /\ At("idle") /\ c.inflight = 0 /\ ~Recovering /\ n.recov < MaxRecov
            /\ d' = [d EXCEPT !.w.pc = "stop", !.w.on = [i \in DOMAIN c.tab |-> c.tab[i].on]]
            /\ c' = [c EXCEPT !.off = IF c.scene = <<>> THEN {} ELSE @,
                             !.carried = c.scene # <<>>]
            /\ n' = [n EXCEPT !.recov = @ + 1]
            /\ UNCHANGED <<a, q, h, want, bad>>
WStop == /\ W("stop") /\ a' = [a EXCEPT !.out = "stopping"]
         /\ d' = [d EXCEPT !.w.pc = "stopped"] /\ UNCHANGED <<c, q, h, n, want, bad>>
WStopped == /\ W("stopped") /\ a.pc = "idle" /\ a' = [a EXCEPT !.out = "stopped"]
            /\ d' = [d EXCEPT !.w.pc = "close"] /\ UNCHANGED <<c, q, h, n, want, bad>>
WClose == /\ W("close")
          /\ d' = IF d.open = {} THEN [d EXCEPT !.w.pc = "rings"]
                  ELSE LET r == Pick(d.open) IN
                       [d EXCEPT !.w.closing = r, !.open = @ \ {r}, !.lost = @ \ {r}]
          /\ UNCHANGED <<c, a, q, h, n, want, bad>>
WJoin == /\ d.w.closing # 0 /\ d.cb # d.w.closing /\ d' = [d EXCEPT !.w.closing = 0]
         /\ UNCHANGED <<c, a, q, h, n, want, bad>>
WRings == /\ W("rings")
          /\ LET o == Obj(a.cur).ents
                 m == Len(h.ring) IN
             h' = [obj |-> [h.obj EXCEPT ![a.cur].ents =
                              [i \in DOMAIN o |-> [o[i] EXCEPT !.ring = m + i]]],
                   ring |-> [r \in 1..(m + Len(o)) |->
                               IF r > m THEN TRUE ELSE h.ring[r] /\ r \notin RingsOf(a.cur)]]
          /\ Note(If(\E r \in RingsOf(a.cur) : ~h.ring[r], "double-free"))
          /\ c' = [c EXCEPT !.drv = [i \in DOMAIN @ |-> 0], !.faults = {}]
          /\ a' = [a EXCEPT !.out = "run"]
          /\ d' = [d EXCEPT !.w.pc = "open", !.w.k = 1, !.broken = {}]
          /\ UNCHANGED <<q, n, want>>
WOpen ==
  /\ W("open")
  /\ LET k == d.w.k
         next == [d EXCEPT !.w.k = @ + 1] IN
     IF k > Len(d.w.on)
     THEN d' = [d EXCEPT !.w.pc = "done", !.w.k = 0] /\ UNCHANGED <<c, bad>>
     ELSE IF ~d.w.on[k] THEN d' = next /\ UNCHANGED <<c, bad>>
     ELSE LET e == Obj(a.cur).ents[k] IN
          \/ /\ d' = [next EXCEPT !.open = @ \cup {e.ring}, !.broken = @ \ {e.id}]
             /\ c' = [c EXCEPT !.drv[k] = e.ring] /\ UNCHANGED bad
          \/ /\ d' = [next EXCEPT !.broken = @ \cup {e.id}]
             /\ c' = [c EXCEPT !.faults = @ \cup {e.id}] /\ UNCHANGED bad
  /\ UNCHANGED <<a, q, h, n, want>>
Worker == WStop \/ WStopped \/ WClose \/ WJoin \/ WRings \/ WOpen
CRecovered ==
  /\ At("idle") /\ d.w.pc = "done"
  /\ c' = Synced(c)
  /\ d' = [d EXCEPT !.w.pc = "none", !.w.on = <<>>]
  /\ UNCHANGED <<a, q, h, n, want, bad>>

---------------------------------------------------------------------------
(* Audio thread. It never waits, allocates or frees. *)
ABegin == /\ a.pc = "idle" /\ a.out = "run"
          /\ a' = [a EXCEPT !.pc = "cmd"]
          /\ UNCHANGED <<c, q, h, d, n, want, bad>>
ACmd == /\ a.pc = "cmd"
        /\ IF q.cmd = <<>> THEN a' = [a EXCEPT !.pc = "dsp"] /\ UNCHANGED <<q, h, bad>>
           ELSE LET x == Head(q.cmd) IN
                /\ q' = [q EXCEPT !.cmd = Tail(@)]
                /\ IF x.k = "swap" THEN a' = [a EXCEPT !.pc = "take"] /\ UNCHANGED <<h, bad>>
                   ELSE Applied(x) /\ a' = After(x)
        /\ UNCHANGED <<c, d, n, want>>
ATake == /\ a.pc = "take"
         /\ IF q.pay = <<>> THEN a' = [a EXCEPT !.pc = "cmd"] /\ UNCHANGED q
            ELSE /\ a' = [a EXCEPT !.pc = "swap", !.held = Head(q.pay)]
                 /\ q' = [q EXCEPT !.pay = Tail(@)]
         /\ UNCHANGED <<c, h, d, n, want, bad>>
(* Kept rings move to the new state; the old state leaves with the others.  *)
ASwap ==
  /\ a.pc = "swap"
  /\ LET o == Obj(a.cur).ents
         w == Obj(a.held).ents
         moved == {w[i].from : i \in DOMAIN w} \ {0} IN
     /\ h' = [h EXCEPT
          !.obj[a.held].ents = [i \in DOMAIN w |->
             IF w[i].from \in DOMAIN o
             THEN [w[i] EXCEPT !.ring = o[w[i].from].ring, !.mute = o[w[i].from].mute,
                                  !.on = o[w[i].from].on]
             ELSE w[i]],
          !.obj[a.cur].ents = [i \in DOMAIN o |->
             IF i \in moved THEN [o[i] EXCEPT !.ring = 0] ELSE o[i]]]
     /\ Note(If(~Obj(a.held).alive \/ ~Obj(a.cur).alive, "use-after-free")
             \cup If(Obj(a.held).born # a.epoch, "late-swap")
             \cup If(\E i \in DOMAIN o \ moved : o[i].mute # 2, "cut"))
     /\ a' = [a EXCEPT !.pc = "ret", !.cur = a.held, !.held = a.cur,
                       !.rec = IF RecRule = "index" THEN @ ELSE RecById(o, w)]
  /\ UNCHANGED <<c, q, d, n, want>>
ARet == /\ a.pc = "ret"
        /\ a' = [a EXCEPT !.pc = "cmd", !.held = 0]
        /\ IF Len(q.ret) < RetCap
           THEN q' = [q EXCEPT !.ret = Append(@, a.held)] /\ UNCHANGED <<h, bad>>
           ELSE h' = Freed(h, a.held) /\ Note({"free-on-audio"}) /\ UNCHANGED q
        /\ UNCHANGED <<c, d, n, want>>
(* Read every ring, and write the recorded input. A fade (mute = 1) takes   *)
(* any number of blocks to reach 0 (mute = 2).                              *)
ADsp == /\ a.pc = "dsp"
        /\ a' = [a EXCEPT !.pc = IF a.ser # 0 THEN "ack" ELSE "idle"]
        /\ \E S \in SUBSET {i \in DOMAIN Obj(a.cur).ents : Obj(a.cur).ents[i].mute = 1} :
             h' = [h EXCEPT !.obj[a.cur].ents =
                     [i \in DOMAIN @ |-> IF i \in S THEN [@[i] EXCEPT !.mute = 2] ELSE @[i]]]
        /\ LET o == Obj(a.cur).ents IN
           Note(If(~Obj(a.cur).alive \/ \E r \in RingsOf(a.cur) : ~h.ring[r], "use-after-free")
                \cup If(a.rec # 0 /\ (a.rec \notin DOMAIN o \/ Who(o[a.rec]) # want),
                        "wrong-record"))
        /\ UNCHANGED <<c, q, d, n, want>>
(* Every volume that was asked for is 0: write the serial number. *)
AAck == /\ a.pc = "ack"
        /\ a' = IF \E i \in DOMAIN Obj(a.cur).ents : Obj(a.cur).ents[i].mute = 1
                THEN [a EXCEPT !.pc = "idle"]
                ELSE [a EXCEPT !.pc = "idle", !.ack = a.ser, !.ser = 0]
        /\ UNCHANGED <<c, q, h, d, n, want, bad>>
InBlock == ACmd \/ ATake \/ ASwap \/ ARet \/ ADsp \/ AAck

---------------------------------------------------------------------------
(* Capture callbacks touch only the ring of their own stream, so one at a   *)
(* time is enough to find a use after free.                                 *)
CbBegin == /\ d.cb = 0
           /\ \E r \in d.open \ d.lost :
                /\ d' = [d EXCEPT !.cb = r] /\ Note(If(~h.ring[r], "use-after-free"))
           /\ UNCHANGED <<c, a, q, h, n, want>>
CbEnd == /\ d.cb # 0 /\ d' = [d EXCEPT !.cb = 0]
         /\ Note(If(~h.ring[d.cb], "use-after-free"))
         /\ UNCHANGED <<c, a, q, h, n, want>>
(* Any open device may disappear, at any time. *)
OwnerId(r) == LET s == CHOOSE s \in DOMAIN h.obj :
                         \E i \in DOMAIN h.obj[s].ents : h.obj[s].ents[i].ring = r
                  i == CHOOSE i \in DOMAIN h.obj[s].ents : h.obj[s].ents[i].ring = r
              IN h.obj[s].ents[i].id
Lose == /\ n.lost < MaxLost
        /\ \E r \in d.open \ d.lost :
             /\ h.ring[r]
             /\ d' = [d EXCEPT !.lost = @ \cup {r}, !.broken = @ \cup IF r \in Range(c.drv) THEN {OwnerId(r)} ELSE {}]
        /\ n' = [n EXCEPT !.lost = @ + 1]
        /\ UNCHANGED <<c, a, q, h, want, bad>>

Next == Request \/ Change \/ CRetry \/ CRecover \/ Worker \/ CRecovered \/ ABegin \/ InBlock \/ CbBegin \/ CbEnd \/ Lose
(* A change and a recovery go on; a block and a callback that began end.     *)
(* Nothing says that a block ever begins, or that anyone asks for a change. *)
Spec == Init /\ [][Next]_vars /\ WF_vars(Change) /\ WF_vars(InBlock) /\ WF_vars(CbEnd)
        /\ WF_vars(Worker) /\ WF_vars(CRecovered) /\ WF_vars(CRetry)
        /\ WF_vars(CLossSeen) /\ WF_vars(CLoss)
(* Only for SceneEnds: blocks keep beginning while the output runs. The     *)
(* bounds of the exploration add that other commands stop coming at last.   *)
SceneSpec == Spec /\ WF_vars(ABegin)

---------------------------------------------------------------------------
Rest == At("idle") /\ c.inflight = 0
Idle == Rest /\ ~Held
Quiet == Idle /\ q.cmd = <<>> /\ a.pc = "idle"
Alive == {s \in DOMAIN h.obj : h.obj[s].alive}
AliveRings == {r \in DOMAIN h.ring : h.ring[r]}

(* I1 *)
KeptStreams == /\ bad \cap {"kept-closed", "opened-twice"} = {}
               /\ c.pc \notin {"idle", "stop", "syncOn"} /\ a.out = "run" => c.keep \subseteq d.open
OutputRuns == a.out # "run" => c.why \in {"timeout", "direct"} \/ Recovering
(* I3 *)
AudioNeverFrees == "free-on-audio" \notin bad
(* True by construction: no step of a block has a condition on others. It    *)
(* only guards the model against a change that adds one.                     *)
AudioNeverWaits == a.pc # "idle" => ENABLED InBlock
OneInFlight == Len(q.pay) + Len(q.ret) + (IF a.held # 0 THEN 1 ELSE 0) <= 1
(* I4 *)
RightTarget == "wrong-target" \notin bad
(* I5 *)
RightRecord == "wrong-record" \notin bad
RecordGoesOn == Quiet /\ want \in {Who(c.tab[i]) : i \in DOMAIN c.tab} => a.rec # 0
TableMatches == Rest => Shape(Obj(a.cur).ents) = Shape(c.tab)
(* I6 *)
FaultsAreReal == Idle => c.faults \subseteq d.broken
SlotsMatch == Idle =>
  /\ d.open = Range(c.drv) \ {0}
  /\ \A i \in DOMAIN c.tab :
       /\ c.drv[i] # 0 => c.drv[i] = Obj(a.cur).ents[i].ring
       /\ (c.drv[i] # 0) <=> (c.tab[i].on /\ c.tab[i].id \notin c.faults)
(* I7 *)
GoalReached == Idle /\ c.res \in {"ok", "rebuilt"} => c.tab = c.goal
RefusedOnlyStops == Idle =>
  /\ c.res \in {"full", "refused", "waits", "dropped"} => c.tab = OffOnly(c.prev, c.goal)
  /\ c.res = "unmade" => c.tab = c.prev
MuteUndone == Quiet => \A i \in DOMAIN Obj(a.cur).ents : Obj(a.cur).ents[i].mute = 0
NoCut == "cut" \notin bad      \* step 2: what goes away is silent first
(* I8 *)
NoLateSwap == "late-swap" \notin bad
MemorySafe == bad \cap {"double-free", "use-after-free"} = {}
NoLeak == Idle => Alive = {a.cur} /\ AliveRings = RingsOf(a.cur)
(* Progress *)
(* RecoveryEnds follows from the fairness of Worker and CRecovered alone. *)
ChangeEnds == (c.pc # "idle") ~> (c.pc = "idle")
RecoveryEnds == Recovering ~> ~Recovering
(* root ADR 0287 *)
SceneEnds == (c.scene # <<>>) ~> (c.scene = <<>>)
(* A change that begins while lost streams wait does not stop everything,   *)
(* and none opens or closes a device while they wait.                       *)
HoldStill == ~(c.waits /\ c.pc = "stopped")
HoldTouchesNothing == "touched-lost" \notin bad
RoomKnown == "late-shortage" \notin bad
(* An input that could not open since the driver came back is not tried again. *)
OpenedOnce == c.pc = "syncOn" => \A p \in c.pend : p[1] \notin c.faults
NewestWaits == ~c.older
TogglesReachDriver == Idle => OffDiff \cup Closed = {}
OffFirst == c.pc \in {"syncScene", "syncOn"} => OffDiff = {}
OffStays == Idle => \A i \in DOMAIN c.tab : c.tab[i].id \in c.off => ~c.tab[i].on /\ c.drv[i] = 0
(* Whatever is refused, the OFFs in a change are accepted, and what it       *)
(* removes is gone or off.                                                  *)
StopsAccepted == Rest /\ c.res \in {"ok", "rebuilt", "full", "refused", "error", "waits", "dropped"} =>
  \A i \in DOMAIN c.tab : c.tab[i].id \in IdsOn(c.goal, FALSE) \cup GoneIds(c.tab, c.goal) => ~c.tab[i].on
(* Once the commands in the queue are applied, the graph has the ON and OFF *)
(* of the configuration.                                                    *)
GraphFollows == Rest => \A i \in DOMAIN c.tab \cap DOMAIN Obj(a.cur).ents :
  LET S == {m \in DOMAIN q.cmd : q.cmd[m].k = "set" /\ q.cmd[m].i = i}
      on == IF S = {} THEN Obj(a.cur).ents[i].on
            ELSE q.cmd[CHOOSE m \in S : \A x \in S : x <= m].on IN
  on = c.tab[i].on

(* Witnesses: each must be violated, or the properties above say nothing.   *)
NeverSwapped == ~(Idle /\ c.res = "ok" /\ n.chg = MaxChg /\ a.epoch = 0)
NeverAppliedThenStopped == ~(c.pc = "dropRet" /\ c.why = "timeout" /\ q.ret # <<>>)
NeverDiscarded == ~(c.pc = "dropPay" /\ c.why = "timeout" /\ q.pay # <<>>)
NeverMuteTimedOut == ~(c.pc = "dropNew" /\ c.why = "timeout" /\ c.new # 0)
NeverOnAfterScene == ~(c.pc = "syncOn" /\ c.res = "ok" /\ OnDiff # {} /\ c.after = "syncOn"
                       /\ Shape(c.tab) # Shape(c.prev))
NeverOffThenScene == ~(Idle /\ c.off # {} /\ c.res = "ok" /\ Shape(c.tab) # Shape(c.prev))
NeverSceneFullAfter == ~(c.pc = "syncOn" /\ c.scene # <<>>)
NeverReopened == ~(Idle /\ n.reop = 1 /\ c.faults = {} /\ n.lost = 1 /\ n.chg = 1)
NeverStopWhileLost == ~(c.why = "timeout" /\ c.pc = "stopped" /\ d.lost # {})
NeverSceneAfterHold == ~(c.pc = "syncScene" /\ c.scene # <<>> /\ n.recov = 0)
NeverLossInSwap == ~(c.pc = "open" /\ WaitsToClose /\ c.k <= Len(c.goal) /\ MustOpen(c.k))
NeverRetried == ~(c.pc = "open" /\ c.asScene /\ c.after = "idle")
NeverCarried == ~(c.pc = "syncScene" /\ c.carried)
NeverDropped == c.res # "dropped"
NeverStopInReserve == ~(Recovering /\ Len(q.cmd) > Usable)
NeverRefused == ~(Recovering /\ c.res = "refused")
NeverChangedAfterRecovery == ~(Idle /\ c.res = "ok" /\ n.recov = 1 /\ n.chg = MaxChg
                               /\ Shape(c.tab) # Shape(c.prev))
NeverOffThenRemoved == ~(Idle /\ c.res = "ok" /\ n.recov = 1 /\ \E i \in DOMAIN c.prev :
                           ~c.prev[i].on /\ c.prev[i].id \notin Ids(c.tab))
NeverLostInChange == ~(c.pc = "wait" /\ d.lost # {})
NeverTurnedOn == ~(Idle /\ c.res = "ok" /\ Turned # <<>> /\ \E i \in DOMAIN Turned : Turned[i].on)
NeverSecondAck == ~(c.pc = "pushPay" /\ a.ack = 2)
NeverFull == ~(Idle /\ c.res = "full")
NeverRestError == ~(Idle /\ c.res = "error")
NeverFault == ~(Idle /\ c.res = "ok" /\ c.faults # {})
NeverRecordedAcross == ~(Quiet /\ c.res = "ok" /\ a.rec # 0 /\ n.chg = MaxChg)
=============================================================================
