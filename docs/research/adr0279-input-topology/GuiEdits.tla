----------------------------- MODULE GuiEdits ------------------------------
(* The edits that the GUI holds while the audio devices recover (root ADR   *)
(* 0287, section 5, I11). Only the last part of a commit is here: what is   *)
(* neither a mute nor an OFF. "remove" removes an input; the daemon turns   *)
(* it off at once when it refuses the removal. The user does not edit while *)
(* an answer is awaited.                                                    *)
EXTENDS Naturals
CONSTANTS MaxEv,       \* bound of the exploration
          HoldEdits,   \* "hold" | "revert": what the first refusal does
          BaseRule,    \* "settled" | "sent": what the edits are compared with
          Resend,      \* "once" | "again" | "never"
          RevertRule   \* "leaveOff" | "undo": whether taking back turns the input on
Edits == {"remove", "volume"}
VARIABLES io,     \* "recovering" | "stalled" | "running"
          conf,   \* the edits that the daemon has
          off,    \* TRUE: the input that "remove" names is off in the daemon
          shown,  \* the edits on the screen
          phase,  \* "idle" | "sent" | "held" | "again"
          tries,  \* how often the held edits were sent again
          asked, told, early, stop,  \* ghosts: what the user asked for; the user was
                  \* told of a refusal; the edits were taken back at the first
                  \* refusal although it was only for the recovery; the
                  \* daemon accepted the OFF of a removal
          n
vars == <<io, conf, off, shown, phase, tries, asked, told, early, stop, n>>
Toggle(S, x) == IF x \in S THEN S \ {x} ELSE S \cup {x}
Event == n < MaxEv /\ n' = n + 1
Init == /\ io \in {"recovering", "running"} /\ conf = {} /\ off = FALSE /\ shown = {}
        /\ phase = "idle" /\ tries = 0 /\ asked = {} /\ told = FALSE /\ early = FALSE
        /\ stop = FALSE /\ n = 0
(* An edit that brings the screen back to the daemon's values ends the wait. *)
Edit(x) ==
  /\ Event /\ phase \in {"idle", "held"}
  /\ shown' = Toggle(shown, x) /\ asked' = shown' /\ told' = FALSE
  /\ phase' = IF shown' = conf THEN "idle" ELSE IF phase = "idle" THEN "sent" ELSE "held"
  /\ UNCHANGED <<io, conf, off, tries, early, stop>>
SendAgain ==
  /\ phase = "held" /\ io = "running" /\ Resend # "never"
  /\ phase' = "again" /\ tries' = tries + 1
  /\ UNCHANGED <<io, conf, off, shown, asked, told, early, stop, n>>
Accepted ==
  /\ phase \in {"sent", "again"} /\ io = "running"
  /\ conf' = shown /\ phase' = "idle" /\ tries' = 0
  /\ off' = (off /\ "remove" \notin conf \ shown) /\ stop' = (stop /\ "remove" \notin conf \ shown)
  /\ UNCHANGED <<io, shown, asked, told, early, n>>
(* waits: the reason is the recovery, or only the stops were applied. *)
Refused ==
  /\ phase \in {"sent", "again"}
  /\ LET waits == io # "running"
         gone == waits /\ "remove" \in shown \ conf
         holds == waits /\ HoldEdits = "hold" /\ (phase = "sent" \/ Resend = "again") IN
     /\ stop' = (stop \/ gone)
     /\ IF holds
        THEN /\ phase' = "held" /\ off' = (off \/ gone)
             /\ shown' = IF BaseRule = "settled" THEN shown ELSE conf
             /\ tries' = IF phase = "sent" THEN 0 ELSE tries
             /\ UNCHANGED <<told, early>>
        ELSE /\ phase' = "idle" /\ shown' = conf /\ told' = TRUE /\ tries' = 0
             /\ off' = ((off \/ gone) /\ RevertRule = "leaveOff")
             /\ early' = (early \/ (waits /\ phase = "sent"))
  /\ UNCHANGED <<io, conf, asked, n>>
Recover == Event /\ io = "running" /\ io' = "recovering"
           /\ UNCHANGED <<conf, off, shown, phase, tries, asked, told, early, stop>>
Stall == io = "recovering" /\ io' = "stalled"
         /\ UNCHANGED <<conf, off, shown, phase, tries, asked, told, early, stop, n>>
Recovered == io # "running" /\ io' = "running"
             /\ UNCHANGED <<conf, off, shown, phase, tries, asked, told, early, stop, n>>
Next == (\E x \in Edits : Edit(x)) \/ SendAgain \/ Accepted \/ Refused
        \/ Recover \/ Stall \/ Recovered
(* A recovery that never ends is not covered: the edits then stay held. *)
Spec == Init /\ [][Next]_vars /\ WF_vars(SendAgain) /\ WF_vars(Accepted \/ Refused)
        /\ WF_vars(Recovered)

EditsKept == shown = asked \/ told
NotTakenBackEarly == ~early
SentOnce == tries <= 1
StaysOff == stop => off
EditsEnd == (phase = "held") ~> (phase = "idle")
NeverAcceptedAgain == ~(phase = "again" /\ io = "running" /\ shown # {})
NeverRefusedAgain == ~(told /\ stop /\ io # "running" /\ ~early)
NeverMerged == ~(phase = "held" /\ shown = Edits)
=============================================================================
