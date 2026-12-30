----------------------------- MODULE ShmRestart -----------------------------
(* One ring of the shared memory of root ADR 0292: the daemon crashes, exits  *)
(* and starts again while the HAL driver attaches, reads and writes.          *)
(* A block is one frame. A sample is a unique number; 0 is silence.           *)
EXTENDS Integers

CONSTANTS
  Dir,        \* "out": the daemon writes, the driver reads. "in": the reverse
  Start,      \* "keep" (root ADR 0292), "today" (5276174), "reset" (stop the driver, then zero)
  InitKind,   \* "run", "none", "bad" (other version), "broken" (positions out of range)
  Cap, Base,  \* ring length, positions of segment 1 at the beginning
  MaxStart,   \* number of daemon starts
  Quota,      \* samples written between two events of the daemon
  Unread,     \* samples in the ring at the beginning
  \* rules of root ADR 0292. FALSE removes one
  RHide,      \* present is cleared first
  RSkipIn,    \* "in": read_pos moves to write_pos
  RZeroOut,   \* "out": unread samples become silence
  ROwner,     \* "out": read_pos is left alone
  RCheckPos,  \* "out": positions out of range make the segment unusable
  RCheckSlot, \* an unfinished segment is unusable
  RNewSeg,    \* an unusable segment is replaced, not zeroed in place
  RTellOld,   \* peer_alive of a replaced segment becomes false
  Rival,      \* a second daemon with another runtime directory starts and exits once
  RRival,     \* it leaves positions, samples and the segment of a living owner alone
  RRivalHide, \* it does not clear the names
  RRivalExit  \* and does not clear peer_alive when it exits

VARIABLES seg, name, nseg,                 \* shared memory
          pc, ep, ds, dop, da, db, dv,     \* daemon
          att, op, os, oa, ob, ov, oe, \* driver
          cnt, left, mark, exempt, last, fresh, stale, replay, needless, \* history
          bpc, ba, bb                      \* second daemon

shm    == <<seg, name, nseg>>
daemon == <<pc, ep, ds, dop, da, db, dv>>
driver == <<att, op, os, oa, ob, ov, oe>>
rival  == <<bpc, ba, bb>>
hist   == <<cnt, left, mark, exempt, last, fresh, stale, replay, needless>>
vars   == <<shm, daemon, driver, hist, rival>>

Segs == 1..(MaxStart + 1)
Min(a, b) == IF a < b THEN a ELSE b
Used(w, r) == IF w > r THEN w - r ELSE 0         \* saturating_sub
Free(w, r) == IF Used(w, r) < Cap THEN Cap - Used(w, r) ELSE 0
Cells == 0..(Cap - 1)
Blank == [valid |-> FALSE, slot |-> FALSE, peer |-> FALSE, present |-> FALSE,
          pid |-> 0, w |-> 0, r |-> 0, buf |-> [c \in Cells |-> 0]]

First ==
  CASE InitKind = "run" ->
         [valid |-> TRUE, slot |-> TRUE, peer |-> TRUE, present |-> TRUE, pid |-> 1,
          w |-> Base + Unread, r |-> Base,
          buf |-> [c \in Cells |-> IF (c - Base) % Cap < Unread THEN ((c - Base) % Cap) + 1 ELSE 0]]
    [] InitKind = "bad" -> [Blank EXCEPT !.peer = TRUE, !.present = TRUE, !.w = Base, !.r = Base]
    [] InitKind = "broken" ->
         [valid |-> TRUE, slot |-> TRUE, peer |-> TRUE, present |-> TRUE, pid |-> 1,
          w |-> IF Dir = "out" THEN 0 ELSE Base, r |-> IF Dir = "out" THEN Base ELSE 0,
          buf |-> [c \in Cells |-> 0]]
    [] OTHER -> Blank

Init ==
  /\ seg = [s \in Segs |-> IF s = 1 THEN First ELSE Blank]
  /\ name = (IF InitKind = "none" THEN 0 ELSE 1)
  /\ nseg = (IF InitKind = "none" THEN 0 ELSE 1)
  /\ pc = (IF InitKind = "run" THEN "run" ELSE "off")
  /\ ep = (IF InitKind = "none" THEN 0 ELSE 1)
  /\ ds = nseg /\ dop = "idle" /\ da = 0 /\ db = 0 /\ dv = 0
  /\ att = (IF InitKind \in {"run", "broken"} THEN 1 ELSE 0)
  /\ op = "idle" /\ os = 0 /\ oa = 0 /\ ob = 0 /\ ov = 0 /\ oe = 0
  /\ cnt = (IF InitKind = "run" THEN Unread ELSE 0) /\ left = Quota
  /\ mark = 0 /\ exempt = 0 /\ last = 0
  /\ fresh = FALSE /\ stale = FALSE /\ replay = FALSE /\ needless = FALSE
  /\ bpc = (IF Rival THEN "look1" ELSE "none") /\ ba = 0 /\ bb = 0

(* The end of a read: v is what was heard, e the start it belongs to. *)
Heard(v, e) ==
  /\ last' = IF v > last THEN v ELSE last
  /\ replay' = (replay \/ (v > 0 /\ v <= last))
  /\ stale' = (stale \/ (v > 0 /\ e = ep /\ pc = "run" /\ v <= mark /\ v # exempt))
  /\ fresh' = (fresh \/ (v > mark /\ pc = "run"))

-----------------------------------------------------------------------------
(* Daemon: life *)
Crash ==
  /\ pc # "off" /\ ep < MaxStart
  /\ pc' = "off" /\ dop' = "idle" /\ da' = 0 /\ db' = 0 /\ dv' = 0 /\ left' = Quota
  /\ UNCHANGED <<shm, driver, ep, ds, cnt, mark, exempt, last, fresh, stale, replay, needless>>

Exit ==
  /\ pc = "run" /\ dop = "idle" /\ ep < MaxStart
  /\ pc' = "off" /\ left' = Quota /\ da' = 0 /\ db' = 0 /\ dv' = 0
  /\ seg' = [seg EXCEPT ![ds].peer = FALSE]
  /\ UNCHANGED <<name, nseg, driver, ep, ds, dop, cnt, mark, exempt, last, fresh, stale, replay, needless>>

BeginStart ==
  /\ pc = "off" /\ ep < MaxStart
  /\ ep' = ep + 1 /\ mark' = cnt /\ fresh' = FALSE
  /\ exempt' = (IF Dir = "in" /\ op = "copied" THEN ov ELSE 0)
  /\ ds' = name
  /\ pc' = IF name = 0 THEN "create" ELSE IF Start = "keep" THEN "look1" ELSE "header"
  /\ UNCHANGED <<shm, driver, dop, da, db, dv, cnt, left, last, stale, replay, needless>>

DGo(p) == pc' = p /\ UNCHANGED <<ep, dop>>
KeepHist == UNCHANGED hist

(* Making a segment: named when it is zero, then initialize_arena. *)
Create ==
  /\ pc = "create"
  /\ nseg' = nseg + 1 /\ name' = nseg + 1 /\ ds' = nseg + 1
  /\ DGo("header") /\ UNCHANGED <<seg, da, db, dv, driver, hist>>

Header ==
  /\ pc = "header"
  /\ seg' = [seg EXCEPT ![ds].valid = TRUE, ![ds].pid = ep, ![ds].peer = (Start # "reset")]
  /\ DGo(IF Start = "reset" THEN "hide0" ELSE "zerow")
  /\ UNCHANGED <<name, nseg, ds, da, db, dv, driver, hist>>

Hide0 ==    \* "reset" only: the driver starts nothing new before the zeroing
  /\ pc = "hide0" /\ seg' = [seg EXCEPT ![ds].present = FALSE] /\ DGo("zerow")
  /\ UNCHANGED <<name, nseg, ds, da, db, dv, driver, hist>>

ZeroW ==
  /\ pc = "zerow" /\ seg' = [seg EXCEPT ![ds].w = 0] /\ DGo("zeror")
  /\ UNCHANGED <<name, nseg, ds, da, db, dv, driver, hist>>

ZeroR ==
  /\ pc = "zeror" /\ seg' = [seg EXCEPT ![ds].r = 0, ![ds].slot = TRUE] /\ DGo("names")
  /\ UNCHANGED <<name, nseg, ds, da, db, dv, driver, hist>>

Names ==
  /\ pc = "names" /\ seg' = [seg EXCEPT ![ds].present = FALSE] /\ DGo("alive")
  /\ UNCHANGED <<name, nseg, ds, da, db, dv, driver, hist>>

(* Looking at an old segment. One position of the two stands still, because   *)
(* its writer, the daemon, is not running.                                    *)
Look1 ==
  /\ pc = "look1" /\ da' = seg[ds].w /\ DGo("look2")
  /\ UNCHANGED <<shm, ds, db, dv, driver, hist>>

InRange(w, r) == w >= r /\ w - r <= Cap
Look2 ==
  /\ pc = "look2"
  /\ LET ok == /\ seg[ds].valid
               /\ RCheckSlot => seg[ds].slot
               /\ (RCheckPos /\ Dir = "out") => InRange(da, seg[ds].r)
     IN /\ DGo(IF ok THEN "hide" ELSE IF RNewSeg THEN "tell" ELSE "header")
        /\ needless' = (needless \/ (~ok /\ seg[ds].valid /\ seg[ds].slot
                                     /\ InitKind # "broken"))
  /\ da' = 0
  /\ UNCHANGED <<shm, ds, db, dv, driver, cnt, left, mark, exempt, last, fresh, stale, replay>>

Tell ==
  /\ pc = "tell"
  /\ seg' = IF RTellOld /\ seg[ds].valid THEN [seg EXCEPT ![ds].peer = FALSE] ELSE seg
  /\ DGo("unlink") /\ UNCHANGED <<name, nseg, ds, da, db, dv, driver, hist>>

Unlink ==
  /\ pc = "unlink" /\ name' = 0 /\ DGo("create")
  /\ UNCHANGED <<seg, nseg, ds, da, db, dv, driver, hist>>

Hide ==
  /\ pc = "hide"
  /\ seg' = IF RHide THEN [seg EXCEPT ![ds].present = FALSE] ELSE seg
  /\ DGo("old1") /\ UNCHANGED <<name, nseg, ds, da, db, dv, driver, hist>>

(* da runs from read_pos to write_pos, db is write_pos. *)
Old1 ==
  /\ pc = "old1" /\ da' = seg[ds].r /\ db' = seg[ds].w /\ DGo("old2")
  /\ UNCHANGED <<shm, ds, dv, driver, hist>>

Old2 ==
  /\ pc = "old2"
  /\ IF Dir = "in" \/ ~ROwner
     THEN /\ seg' = IF Dir = "in" /\ ~RSkipIn THEN seg ELSE [seg EXCEPT ![ds].r = db]
          /\ da' = 0 /\ db' = 0 /\ DGo("pid")
     ELSE IF RZeroOut /\ da < db
     THEN /\ seg' = [seg EXCEPT ![ds].buf[da % Cap] = 0]
          /\ da' = da + 1 /\ UNCHANGED db /\ DGo("old2")
     ELSE seg' = seg /\ da' = 0 /\ db' = 0 /\ DGo("pid")
  /\ UNCHANGED <<name, nseg, ds, dv, driver, hist>>

Pid ==
  /\ pc = "pid" /\ seg' = [seg EXCEPT ![ds].pid = ep] /\ DGo("alive")
  /\ UNCHANGED <<name, nseg, ds, da, db, dv, driver, hist>>

Alive ==
  /\ pc = "alive" /\ seg' = [seg EXCEPT ![ds].peer = TRUE] /\ DGo("publish")
  /\ UNCHANGED <<name, nseg, ds, da, db, dv, driver, hist>>

Publish ==
  /\ pc = "publish" /\ seg' = [seg EXCEPT ![ds].present = TRUE] /\ DGo("run")
  /\ left' = Quota
  /\ UNCHANGED <<name, nseg, ds, da, db, dv, driver, cnt, mark, exempt, last, fresh, stale, replay, needless>>

StartStep == \/ Create \/ Header \/ Hide0 \/ ZeroW \/ ZeroR \/ Names \/ Look1 \/ Look2 \/ Tell
             \/ Unlink \/ Hide \/ Old1 \/ Old2 \/ Pid \/ Alive \/ Publish

-----------------------------------------------------------------------------
(* One ring operation: own position, other position, sample, own position.    *)
(* A read of a slot without its fixed fields gives silence.                   *)
(* a, b are the own and the other position, v the sample or -1 for none.      *)
IsWriter(who) == (who = "daemon") = (Dir = "out")
Own(who, s) == IF IsWriter(who) THEN seg[s].w ELSE seg[s].r
Other(who, s) == IF IsWriter(who) THEN seg[s].r ELSE seg[s].w

CopyTo(who, s, a, b, v) ==  \* v is the next value of dv or ov
  IF IsWriter(who)
  THEN IF Free(a, b) > 0 /\ left > 0
       THEN /\ v = cnt + 1 /\ cnt' = cnt + 1 /\ left' = left - 1
            /\ seg' = [seg EXCEPT ![s].buf[a % Cap] = cnt + 1]
       ELSE v = -1 /\ UNCHANGED <<cnt, left, seg>>
  ELSE /\ v = (IF Used(b, a) > 0 /\ seg[s].slot THEN seg[s].buf[a % Cap] ELSE -1)
       /\ UNCHANGED <<cnt, left, seg>>

StoreOwn(who, s, a, v) ==
  LET n == IF v = -1 THEN a ELSE a + 1
  IN seg' = IF IsWriter(who) THEN [seg EXCEPT ![s].w = n] ELSE [seg EXCEPT ![s].r = n]

DOwn ==
  /\ pc = "run" /\ dop = "idle" /\ da' = Own("daemon", ds) /\ dop' = "own"
  /\ UNCHANGED <<shm, pc, ep, ds, db, dv, driver, hist>>
DOther ==
  /\ pc = "run" /\ dop = "own" /\ db' = Other("daemon", ds) /\ dop' = "both"
  /\ UNCHANGED <<shm, pc, ep, ds, da, dv, driver, hist>>
DCopy ==
  /\ pc = "run" /\ dop = "both" /\ dop' = "copied"
  /\ dv' \in (-1)..(cnt + 1) /\ CopyTo("daemon", ds, da, db, dv')
  /\ UNCHANGED <<name, nseg, pc, ep, ds, da, db, driver, mark, exempt, last, fresh, stale, replay, needless>>
DStore ==
  /\ pc = "run" /\ dop = "copied" /\ StoreOwn("daemon", ds, da, dv)
  /\ dop' = "idle" /\ da' = 0 /\ db' = 0 /\ dv' = 0
  /\ IF IsWriter("daemon") THEN UNCHANGED <<last, fresh, stale, replay>> ELSE Heard(dv, ep)
  /\ UNCHANGED <<name, nseg, pc, ep, ds, driver, cnt, left, mark, exempt, needless>>
DaemonRing == DOwn \/ DOther \/ DCopy \/ DStore

-----------------------------------------------------------------------------
(* Driver. An operation keeps the segment that it began with.                *)
VCheck ==
  /\ op = "idle" /\ att # 0 /\ seg[att].valid /\ seg[att].peer /\ seg[att].present
  /\ op' = "checked" /\ os' = att /\ oe' = (IF pc = "run" THEN ep ELSE 0)
  /\ UNCHANGED <<shm, daemon, att, oa, ob, ov, hist>>
VOwn ==
  /\ op = "checked" /\ oa' = Own("driver", os) /\ op' = "own"
  /\ UNCHANGED <<shm, daemon, att, os, ob, ov, oe, hist>>
VOther ==
  /\ op = "own" /\ ob' = Other("driver", os) /\ op' = "both"
  /\ UNCHANGED <<shm, daemon, att, os, oa, ov, oe, hist>>
VCopy ==
  /\ op = "both" /\ op' = "copied"
  /\ ov' \in (-1)..(cnt + 1) /\ CopyTo("driver", os, oa, ob, ov')
  /\ UNCHANGED <<name, nseg, daemon, att, os, oa, ob, oe, mark, exempt, last, fresh, stale, replay, needless>>
VStore ==
  /\ op = "copied" /\ StoreOwn("driver", os, oa, ov)
  /\ op' = "idle" /\ os' = 0 /\ oa' = 0 /\ ob' = 0 /\ ov' = 0 /\ oe' = 0
  /\ IF IsWriter("driver") THEN UNCHANGED <<last, fresh, stale, replay>> ELSE Heard(ov, oe)
  /\ UNCHANGED <<name, nseg, daemon, att, cnt, left, mark, exempt, needless>>
DriverRing == VCheck \/ VOwn \/ VOther \/ VCopy \/ VStore

(* The monitor thread, every 50 ms. A changed engine_pid alone does not detach: *)
(* poll_shm_updates has stored the new one before the comparison.             *)
Detach ==
  /\ att # 0 /\ (~seg[att].valid \/ ~seg[att].peer)
  /\ att' = 0 /\ UNCHANGED <<shm, daemon, op, os, oa, ob, ov, oe, hist>>
Attach ==
  /\ att = 0 /\ name # 0 /\ seg[name].valid
  /\ att' = name
  /\ UNCHANGED <<shm, daemon, op, os, oa, ob, ov, oe, hist>>
Monitor == Detach \/ Attach

(* The second daemon starts while the first one runs. Its own ring operations *)
(* are left out. It may stop at any step. "take" is what it does if it takes the owner for dead.       *)
BGo(q) == bpc' = q
BLook1 == bpc = "look1" /\ ba' = seg[name].w /\ BGo("look2") /\ UNCHANGED <<seg, name, nseg, bb>>
BLook2 ==
  /\ bpc = "look2" /\ ba' = (IF Dir = "in" THEN seg[name].w ELSE seg[name].r) /\ bb' = ba
  /\ BGo(IF RRival THEN IF RRivalHide THEN "publish" ELSE "hide" ELSE IF Dir = "out" /\ ~InRange(ba, seg[name].r) THEN "tell" ELSE "take")
  /\ UNCHANGED shm
BTell == bpc = "tell" /\ seg' = [seg EXCEPT ![name].peer = FALSE] /\ BGo("new") /\ UNCHANGED <<name, nseg, ba, bb>>
BNew ==
  /\ bpc = "new" /\ nseg' = nseg + 1 /\ name' = nseg + 1
  /\ seg' = [seg EXCEPT ![nseg + 1] = [Blank EXCEPT !.valid = TRUE, !.slot = TRUE, !.peer = TRUE]]
  /\ BGo("hide") /\ UNCHANGED <<ba, bb>>
BTake ==
  /\ bpc = "take" /\ UNCHANGED <<name, nseg, bb>>
  /\ IF Dir = "in" THEN seg' = [seg EXCEPT ![name].r = ba] /\ BGo("hide") /\ UNCHANGED ba
     ELSE IF ba < bb THEN seg' = [seg EXCEPT ![name].buf[ba % Cap] = 0] /\ ba' = ba + 1 /\ BGo("take")
     ELSE seg' = seg /\ BGo("hide") /\ UNCHANGED ba
BHide == bpc = "hide" /\ seg' = [seg EXCEPT ![name].present = FALSE] /\ BGo("publish") /\ UNCHANGED <<name, nseg, ba, bb>>
BPublish == bpc = "publish" /\ seg' = [seg EXCEPT ![name].present = TRUE] /\ BGo("run") /\ UNCHANGED <<name, nseg, ba, bb>>
BExit ==
  /\ bpc = "run" /\ BGo("done") /\ UNCHANGED <<name, nseg, ba, bb>>
  /\ seg' = IF RRivalExit THEN seg ELSE [seg EXCEPT ![name].peer = FALSE]
RivalStep == (BLook1 \/ BLook2 \/ BTell \/ BNew \/ BTake \/ BHide \/ BPublish \/ BExit)
             /\ UNCHANGED <<daemon, driver, hist>>

Next == \/ (Crash \/ Exit \/ BeginStart \/ StartStep \/ DaemonRing \/ DriverRing \/ Monitor) /\ UNCHANGED rival
        \/ RivalStep

(* Crash, Exit and BeginStart have no fairness. The threads that run go on.  *)
Spec == Init /\ [][Next]_vars
        /\ WF_vars(StartStep /\ UNCHANGED rival) /\ WF_vars(DaemonRing /\ UNCHANGED rival)
        /\ WF_vars(DriverRing /\ UNCHANGED rival) /\ WF_vars(Monitor /\ UNCHANGED rival)

-----------------------------------------------------------------------------
(* I1. Segment 1 of "broken" is out of range until a start has finished. *)
Skip(s) == InitKind = "broken" /\ s = 1 /\ (pc # "run" \/ name # 1)
RangeOK == \A s \in Segs : Skip(s) \/ InRange(seg[s].w, seg[s].r)
RangeRunning == pc = "run" => RangeOK   \* zeroing breaks the range for a moment; this one ignores it
(* I2 *)
NeverBack == [][\A s \in Segs : seg'[s].w >= seg[s].w /\ seg'[s].r >= seg[s].r]_vars
OwnSide ==  \* a start leaves the position of the driver alone
  [][pc # "run" /\ pc' # pc =>
     \A s \in Segs : IF Dir = "out" THEN seg'[s].r = seg[s].r ELSE seg'[s].w = seg[s].w]_vars
(* I3 *)
NoStale == ~stale
NoReplay == ~replay
(* I4: a replaced segment changes only in peer_alive, and by the driver *)
OldUntouched ==
  [][\A s \in Segs : (s # name /\ s <= nseg /\ op' = op) =>
       [seg'[s] EXCEPT !.peer = FALSE] = [seg[s] EXCEPT !.peer = FALSE]]_vars
NoNeedless == ~needless
(* After a start, a new sample is heard unless the daemon stops again. *)
Sounds == (pc = "run") ~> (fresh \/ pc # "run")

(* I6: the second daemon does no harm to the living owner. *)
OwnerKept == Rival => name = 1 /\ seg[1].peer
NotSilenced ==
  [][Rival => \A c \in Cells : (seg[1].buf[c] > 0 /\ \E q \in seg[1].r..(seg[1].w - 1) : q % Cap = c)
                              => seg'[1].buf[c] # 0]_vars

(* Reachability. Each is expected to fail. *)
NeverFreshAfterCrash == ~(ep = MaxStart /\ fresh)
NeverReplaced == nseg < 2
NeverInFlightOverStart == ~(op = "copied" /\ oe # 0 /\ oe < ep /\ pc = "run")
=============================================================================
