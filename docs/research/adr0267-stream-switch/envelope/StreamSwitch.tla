---------------------------- MODULE StreamSwitch ----------------------------
(* The two-face switch of root ADR 0262, "stream hand-over".                *)
(* Each load, store and frame copy is its own step, so the other process    *)
(* can run, and the player can die, between any two of them.                *)
EXTENDS Naturals, FiniteSets
CONSTANTS
  Cap,        \* frames in one face
  FadeFrames, \* a small finite stand-in for the 240-frame fade
  Block,      \* frames in one block of the daemon
  Margin,     \* distance from the read position to the switch
  Head,       \* frames written before the switch is published
  FillTo,     \* the player stops filling here (keeps the model finite)
  MaxOps, MaxCrash, MaxDaemonRestart,
  WaitRule,   \* "none" | "readpos" | "ack": when the other face is free
  FaceCheck,  \* TRUE: forbid reuse of an old face while a running block reads it
  AllFaceCheck, \* negative control: also forbid filling a distinct slot in the active face
  WitnessActiveFill, \* negative invariant used to prove the active-face fill is reachable
  PriorityOps, \* queued operations go before routine filling when the old face is free
  StartFull,  \* TRUE: a stream already plays and its face is full
  Clamp       \* TRUE: never switch later than the end of the written frames

VARIABLES
  mem,                          \* mem[face][slot] = <<position, generation>>
  readPos, sw, ack, wpos,       \* shared words
  dpc, dsw, dr, dw, di, dk, dactive, \* daemon and block-active snapshot
  ppc, op, psw, ppos, pi, pr,   \* player
  crashes, restarts, epoch, pepoch, clipped, expectedClip, underruns, idleBase,
  gain, missingRun, presentRun, bad

vars == <<mem, readPos, sw, ack, wpos, dpc, dsw, dr, dw, di, dk, dactive,
          ppc, op, psw, ppos, pi, pr, crashes, restarts, epoch, pepoch,
          clipped, expectedClip, underruns, idleBase, gain, missingRun, presentRun, bad>>
shared == <<mem, readPos, sw, ack, wpos>>
daemon == <<dpc, dsw, dr, dw, di, dk, dactive, gain, missingRun, presentRun>>
bounds == <<crashes, restarts, epoch>>
Active == sw.gen > 0 \/ (StartFull /\ restarts = 0)

Min(a, b) == IF a < b THEN a ELSE b
Max(a, b) == IF a > b THEN a ELSE b
FaceAt(s, p) == IF p >= s.pos THEN s.face ELSE 1 - s.face
GenAt(s, p)  == IF p >= s.pos THEN s.gen ELSE s.prev
(* First position from r that the daemon cannot read. *)
Limit(s, w, r) ==
  IF r >= s.pos THEN Max(r, w[s.face])
  ELSE IF w[1 - s.face] < s.pos THEN Max(r, w[1 - s.face])
  ELSE Max(s.pos, w[s.face])

FreshSw == [face |-> 0, pos |-> 0, gen |-> 0, prev |-> 0]
SwitchWord(s) == <<s.face, s.pos>>
Init ==
  /\ mem = [f \in {0, 1} |-> [s \in 0..Cap-1 |-> IF StartFull /\ f = 0 THEN <<s, 0>> ELSE <<0, 0>>]]
  /\ readPos = 0 /\ sw = FreshSw /\ ack = SwitchWord(FreshSw)
  /\ wpos = [f \in {0, 1} |-> IF StartFull /\ f = 0 THEN Cap ELSE 0]
  /\ dpc = "load" /\ dsw = FreshSw /\ dr = 0 /\ dw = [f \in {0, 1} |-> 0]
  /\ di = 0 /\ dk = 0 /\ dactive = StartFull
  /\ ppc = "ready" /\ op = 0 /\ psw = FreshSw /\ ppos = 0 /\ pi = 0 /\ pr = 0
  /\ crashes = 0 /\ restarts = 0 /\ epoch = 0 /\ pepoch = 0
  /\ clipped = 0 /\ expectedClip = 0 /\ underruns = 0 /\ idleBase = 0
  /\ gain = (IF StartFull THEN FadeFrames ELSE 0)
  /\ missingRun = 0 /\ presentRun = 0 /\ bad = "ok"

---------------------------------------------------------------------------
player == <<ppc, op, psw, ppos, pi, pr, pepoch>>

DLoad == /\ dpc = "load" /\ dsw' = sw /\ dactive' = Active
         /\ dr = readPos /\ dpc' = "limit"
         /\ clipped' = clipped + (IF sw.gen # dsw.gen /\ sw.pos < readPos THEN 1 ELSE 0)
         /\ expectedClip' = expectedClip +
              (IF sw.gen # dsw.gen /\ sw.pos < readPos /\ wpos[sw.face] > sw.pos THEN 1 ELSE 0)
         /\ UNCHANGED <<shared, dr, dw, di, dk, gain, missingRun, presentRun,
                       player, bounds, underruns, idleBase, bad>>
DLimit == /\ dpc = "limit" /\ dw' = wpos /\ di' = 0
          /\ dk' = Min(Block, Limit(dsw, wpos, dr) - dr) /\ dpc' = "copy"
          /\ UNCHANGED <<shared, dsw, dr, dactive, gain, missingRun, presentRun,
                        player, bounds, clipped, expectedClip, underruns, idleBase, bad>>
DCopy == /\ dpc = "copy" /\ di < Block
         /\ LET p == dr + di IN
            bad' = IF di >= dk \/ mem[FaceAt(dsw, p)][p % Cap] = <<p, GenAt(dsw, p)>>
                   THEN bad ELSE "mixed"
         /\ gain' = IF di < dk THEN Min(FadeFrames, gain + 1)
                    ELSE IF gain > 0 THEN gain - 1 ELSE 0
         /\ presentRun' = IF di < dk THEN Min(FadeFrames, presentRun + 1) ELSE 0
         /\ missingRun' = IF di >= dk THEN Min(FadeFrames, missingRun + 1) ELSE 0
         /\ di' = di + 1
         /\ UNCHANGED <<shared, dpc, dsw, dr, dw, dk, dactive, player, bounds,
                       clipped, expectedClip, underruns, idleBase>>
DStore == /\ dpc = "copy" /\ di = Block
          /\ readPos' = dr + dk /\ dr' = dr + dk /\ dpc' = "ack"
          /\ underruns' = Min(2, underruns + (IF dactive THEN Block - dk ELSE 0))
          /\ UNCHANGED <<mem, sw, ack, wpos, dsw, dw, di, dk, dactive, gain, missingRun,
                        presentRun, player, bounds, clipped, expectedClip, idleBase, bad>>
DAck == /\ dpc = "ack" /\ ack' = SwitchWord(dsw) /\ dpc' = "load"
        /\ UNCHANGED <<mem, readPos, sw, wpos, dsw, dr, dw, di, dk, dactive, gain,
                      missingRun, presentRun, player, bounds, clipped, expectedClip,
                      underruns, idleBase, bad>>
Daemon == DLoad \/ DLimit \/ DCopy \/ DStore \/ DAck

---------------------------------------------------------------------------
Reading == dpc = "copy" /\ di < dk
WillRead(f, slot) ==
  Reading /\ \E p \in (dr + di)..(dr + dk - 1) : FaceAt(dsw, p) = f /\ p % Cap = slot
Put(f, p, g) ==
  /\ mem' = [mem EXCEPT ![f][p % Cap] = <<p, g>>]
  /\ bad' = IF WitnessActiveFill /\ f = sw.face /\ Reading
                   /\ (\E s \in 0..Cap-1 : WillRead(f, s)) /\ ~WillRead(f, p % Cap)
            THEN "active-fill"
            ELSE IF f = sw.face /\ p < readPos THEN "behind"
            ELSE IF WillRead(f, p % Cap) THEN "overwrite"
            ELSE IF FaceCheck /\ (AllFaceCheck \/ f # sw.face)
                    /\ (\E s \in 0..Cap-1 : WillRead(f, s)) THEN "face"
            ELSE bad

FaceFree == CASE WaitRule = "none" -> TRUE
              [] WaitRule = "readpos" -> readPos >= sw.pos
              [] WaitRule = "ack" -> ack = SwitchWord(sw) /\ readPos >= sw.pos
keep == UNCHANGED <<daemon, bounds, clipped, expectedClip, underruns, idleBase>>
New == 1 - psw.face

(* 1. choose the position. The request stays pending until the switch. *)
PBegin == /\ ppc = "ready" /\ op < MaxOps /\ FaceFree
          /\ psw' = sw /\ pr' = readPos /\ ppc' = "choose"
          /\ UNCHANGED <<shared, op, ppos, pi, pepoch, bad>> /\ keep
PChoose == /\ ppc = "choose"
           /\ ppos' = LET want == pr + Margin
                          end == Max(pr, wpos[psw.face])
                      IN IF Clamp THEN Min(want, end) ELSE want
           /\ pi' = 0 /\ ppc' = "head"
           /\ UNCHANGED <<shared, op, psw, pr, pepoch, bad>> /\ keep
(* 2. write the head into the face that is not used. *)
PHead == /\ ppc = "head" /\ pi < Head
         /\ Put(New, ppos + pi, sw.gen + 1) /\ pi' = pi + 1
         /\ UNCHANGED <<readPos, sw, ack, wpos, ppc, op, psw, ppos, pr, pepoch>> /\ keep
PHeadEnd == /\ ppc = "head" /\ pi = Head
            /\ wpos' = [wpos EXCEPT ![New] = ppos + Head] /\ ppc' = "check"
            /\ UNCHANGED <<mem, readPos, sw, ack, op, psw, ppos, pi, pr, pepoch, bad>> /\ keep
(* 3. start again when the daemon is within one block, unless it must stop there. *)
AtEnd == Clamp /\ ppos >= wpos[psw.face]
PCheck == /\ ppc = "check"
          /\ ppc' = IF ~AtEnd /\ readPos + Block > ppos THEN "retry" ELSE "publish"
          /\ UNCHANGED <<shared, op, psw, ppos, pi, pr, pepoch, bad>> /\ keep
PRetry == /\ ppc = "retry" /\ pr' = readPos /\ ppc' = "choose"
          /\ UNCHANGED <<shared, op, psw, ppos, pi, pepoch, bad>> /\ keep
(* 4. publish. *)
PPublish == /\ ppc = "publish"
            /\ sw' = [face |-> New, pos |-> ppos, gen |-> sw.gen + 1, prev |-> sw.gen]
            /\ bad' = IF sw.gen > 0 /\ ppos <= sw.pos THEN "nonmonotonic" ELSE bad
            /\ op' = op + 1 /\ ppc' = "ready"
            /\ UNCHANGED <<mem, readPos, ack, wpos, psw, ppos, pi, pr, pepoch>> /\ keep
(* 5. fill the face in use, only as far as it has room. *)
PFill == /\ ppc = "ready" /\ (StartFull \/ sw.gen > 0) /\ crashes = 0
         /\ (~PriorityOps \/ op >= MaxOps \/ ~FaceFree)
         /\ wpos[sw.face] < Min(FillTo, readPos + Cap)
         /\ Put(sw.face, wpos[sw.face], sw.gen) /\ ppc' = "filled"
         /\ UNCHANGED <<readPos, sw, ack, wpos, op, psw, ppos, pi, pr, pepoch>> /\ keep
PFilled == /\ ppc = "filled"
           /\ wpos' = [wpos EXCEPT ![sw.face] = @ + 1] /\ ppc' = "ready"
           /\ UNCHANGED <<mem, readPos, sw, ack, op, psw, ppos, pi, pr, pepoch, bad>> /\ keep
Player == pepoch = epoch /\
  (PBegin \/ PChoose \/ PHead \/ PHeadEnd \/ PCheck \/ PRetry \/ PPublish \/ PFill \/ PFilled)

(* The player dies between any two steps. The next one knows only the shared words. *)
Crash == /\ crashes < MaxCrash /\ ppc # "down" /\ crashes' = crashes + 1 /\ ppc' = "down"
         /\ UNCHANGED <<shared, daemon, op, psw, ppos, pi, pr, pepoch,
                       restarts, epoch, clipped, expectedClip, underruns, idleBase, bad>>
Start == /\ ppc = "down" /\ ppc' = "ready" /\ psw' = FreshSw /\ ppos' = 0 /\ pi' = 0 /\ pr' = 0
         /\ pepoch' = epoch
         /\ UNCHANGED <<shared, daemon, op, bounds, clipped, expectedClip,
                       underruns, idleBase, bad>>
(* The daemon starts on a new mapping. A player of the old epoch keeps writing to the old one, *)
(* which nobody reads, so its steps are left out until it attaches again.                      *)
DaemonRestart ==
  /\ restarts < MaxDaemonRestart /\ restarts' = restarts + 1 /\ epoch' = epoch + 1
  /\ mem' = [f \in {0, 1} |-> [s \in 0..Cap-1 |-> <<0, 0>>]]
  /\ readPos' = 0 /\ sw' = FreshSw /\ ack' = SwitchWord(FreshSw) /\ wpos' = [f \in {0, 1} |-> 0]
  /\ dpc' = "load" /\ dsw' = FreshSw /\ dr' = 0 /\ dw' = [f \in {0, 1} |-> 0]
  /\ di' = 0 /\ dk' = 0 /\ dactive' = FALSE
  /\ gain' = 0 /\ missingRun' = 0 /\ presentRun' = 0
  /\ idleBase' = underruns
  /\ UNCHANGED <<player, crashes, clipped, expectedClip, underruns, bad>>
Attach == /\ pepoch < epoch /\ ppc # "down" /\ pepoch' = epoch /\ ppc' = "ready"
          /\ psw' = FreshSw /\ ppos' = 0 /\ pi' = 0 /\ pr' = 0
          /\ UNCHANGED <<shared, daemon, op, bounds, clipped, expectedClip,
                        underruns, idleBase, bad>>

Next == Daemon \/ Player \/ Crash \/ Start \/ DaemonRestart \/ Attach
Spec == Init /\ [][Next]_vars
        /\ WF_vars(Daemon) /\ WF_vars(Player) /\ WF_vars(Start) /\ WF_vars(Attach)

---------------------------------------------------------------------------
Clean == bad = "ok"                       \* I5, and no write to a frame being read
ReadWithinWritten == readPos <= Max(wpos[0], wpos[1])                          \* I8
FadeRange == gain \in 0..FadeFrames
ClipBound == clipped <= op
FadeCompletes == (missingRun = FadeFrames => gain = 0)
                 /\ (presentRun = FadeFrames => gain = FadeFrames)
ClipExact == clipped = expectedClip
IdleNoUnderrun == ~Active => underruns = idleBase
IdleBlockNoUnderrun == dpc = "ack" /\ ~dactive => underruns = idleBase
NoIdleBlockPublish == ~(dpc = "copy" /\ di = Block /\ ~dactive
                        /\ Active /\ dk < Block)
NoFadeOut == missingRun < FadeFrames
NoFadeIn == presentRun < FadeFrames
NoClip == clipped = 0
Done == op = MaxOps
SwitchesEnd == <>Done                     \* every request is published
SwitchesHeard == <>[](Done /\ readPos >= sw.pos)  \* and the daemon reaches the last one
=============================================================================
