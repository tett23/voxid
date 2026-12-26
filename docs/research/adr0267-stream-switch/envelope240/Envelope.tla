------------------------------ MODULE Envelope ------------------------------
EXTENDS Naturals
CONSTANTS FadeFrames, MaxSessions
VARIABLES mode, gain, missingRun, presentRun, underruns, idleTicks,
          idleBase, sessions
vars == <<mode, gain, missingRun, presentRun, underruns, idleTicks,
          idleBase, sessions>>

Init ==
  /\ mode = "idle" /\ gain = 0 /\ missingRun = 0
  /\ presentRun = 0 /\ underruns = 0 /\ idleTicks = 0
  /\ idleBase = 0 /\ sessions = 0

IdleTick ==
  /\ mode = "idle" /\ idleTicks < 2
  /\ idleTicks' = idleTicks + 1
  /\ UNCHANGED <<mode, gain, missingRun, presentRun, underruns,
                idleBase, sessions>>
Activate ==
  /\ mode = "idle" /\ sessions < MaxSessions
  /\ mode' = "starting" /\ sessions' = sessions + 1
  /\ missingRun' = 0 /\ presentRun' = 0
  /\ UNCHANGED <<gain, underruns, idleTicks, idleBase>>
InitialSample ==
  /\ mode = "starting" /\ gain < FadeFrames
  /\ gain' = gain + 1 /\ presentRun' = presentRun + 1
  /\ mode' = IF gain' = FadeFrames THEN "playing" ELSE "starting"
  /\ UNCHANGED <<missingRun, underruns, idleTicks, idleBase, sessions>>
Lose ==
  /\ mode = "playing" /\ mode' = "missing"
  /\ UNCHANGED <<gain, missingRun, presentRun, underruns,
                idleTicks, idleBase, sessions>>
MissingSample ==
  /\ mode = "missing" /\ gain > 0
  /\ gain' = gain - 1 /\ missingRun' = missingRun + 1
  /\ underruns' = underruns + 1
  /\ UNCHANGED <<mode, presentRun, idleTicks, idleBase, sessions>>
Park ==
  /\ mode = "missing" /\ gain = 0
  /\ mode' = "idle" /\ idleBase' = underruns /\ idleTicks' = 0
  /\ UNCHANGED <<gain, missingRun, presentRun, underruns, sessions>>
Restore ==
  /\ mode = "missing" /\ gain = 0 /\ mode' = "recovering"
  /\ presentRun' = 0
  /\ UNCHANGED <<gain, missingRun, underruns, idleTicks,
                idleBase, sessions>>
RecoveredSample ==
  /\ mode = "recovering" /\ gain < FadeFrames
  /\ gain' = gain + 1 /\ presentRun' = presentRun + 1
  /\ mode' = IF gain' = FadeFrames THEN "done" ELSE "recovering"
  /\ UNCHANGED <<missingRun, underruns, idleTicks, idleBase, sessions>>

Next == IdleTick \/ Activate \/ InitialSample \/ Lose \/ MissingSample
        \/ Park \/ Restore \/ RecoveredSample
Spec == Init /\ [][Next]_vars

Range == gain \in 0..FadeFrames /\ missingRun \in 0..FadeFrames
         /\ presentRun \in 0..FadeFrames
IdleHasNoUnderrun == mode = "idle" => underruns = idleBase
IdleHasNoSound == mode = "idle" => gain = 0
LinearDown == mode = "missing" => gain + missingRun = FadeFrames
LinearUp == mode = "recovering" => gain = presentRun
Endpoints == ((mode = "missing" /\ missingRun = FadeFrames) => gain = 0)
             /\ (mode = "done" => gain = FadeFrames)
NoDone == mode # "done"
=============================================================================
