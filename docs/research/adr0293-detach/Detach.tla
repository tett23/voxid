------------------------------- MODULE Detach -------------------------------
(* Root ADR 0293: the monitor thread of the HAL driver unmaps the shared      *)
(* memory while audio operations may still use it. Operations 1..Same run on  *)
(* device 1 and may overlap. Every other operation has its own device.        *)
(* Every step is sequentially consistent.                                     *)
EXTENDS Integers, FiniteSets
CONSTANTS Ops, Same,  \* number of operations at a time, number of them on device 1
          Maps, Limit, \* mappings that are opened, old mappings that are kept
          Wait,       \* TRUE: root ADR 0293. FALSE: b7c170e, unmap at once
          CountFirst, \* an operation counts itself before it loads the pointer
          HideFirst,  \* the monitor clears the pointer before it looks at the counts
          GiveUp,     \* after a time the next detach no longer waits for the last one
          KeepLate,   \* a mapping whose time is over stays mapped
          UseLimit    \* no detach while Limit old mappings are there
VARIABLES ptr, mapped, opened, old, seen, latest, want, late, \* monitor
          at, use, count                                      \* audio
mon == <<ptr, mapped, opened, old, seen, latest, want, late>>
aud == <<at, use, count>>
vars == <<mon, aud>>
Threads == 1..Ops
Dev(t) == IF t <= Same THEN 1 ELSE t
Devices == {Dev(t) : t \in Threads}

Init == /\ ptr = 1 /\ mapped = {1} /\ opened = 1 /\ old = {} /\ latest = 0
        /\ seen = [m \in 1..Maps |-> {}] /\ want = FALSE /\ late = FALSE
        /\ at = [t \in Threads |-> "idle"] /\ use = [t \in Threads |-> 0]
        /\ count = [d \in Devices |-> 0]

Go(t, a) == at' = [at EXCEPT ![t] = a]
Load(t) == use' = [use EXCEPT ![t] = ptr] /\ UNCHANGED count
Inc(t) == count' = [count EXCEPT ![Dev(t)] = @ + 1] /\ UNCHANGED use
Enter(t) == at[t] = "idle" /\ Go(t, "half") /\ (IF CountFirst THEN Inc(t) ELSE Load(t))
Second(t) == at[t] = "half" /\ Go(t, "touch") /\ (IF CountFirst THEN Load(t) ELSE Inc(t))
Touch(t) == at[t] = "touch" /\ Go(t, "leave") /\ UNCHANGED <<use, count>>
Leave(t) == /\ at[t] = "leave" /\ Go(t, "idle") /\ use' = [use EXCEPT ![t] = 0]
            /\ count' = [count EXCEPT ![Dev(t)] = @ - 1]
Audio(t) == (Enter(t) \/ Second(t) \/ Touch(t) \/ Leave(t)) /\ UNCHANGED mon

Ask == /\ ~want /\ opened < Maps /\ want' = TRUE
       /\ UNCHANGED <<ptr, mapped, opened, old, seen, latest, late, aud>>
Tick == /\ GiveUp /\ want /\ latest \in old /\ ~late /\ late' = TRUE
        /\ UNCHANGED <<ptr, mapped, opened, old, seen, latest, want, aud>>
Room == ~UseLimit \/ Cardinality(old) < Limit
Retire == /\ want /\ ptr # 0 /\ Room /\ (latest \notin old \/ late)
          /\ old' = old \cup {ptr} /\ latest' = ptr /\ want' = FALSE /\ late' = FALSE
          /\ ptr' = IF HideFirst THEN 0 ELSE ptr
          /\ mapped' = IF late /\ ~KeepLate THEN mapped \ {latest} ELSE mapped
          /\ UNCHANGED <<opened, seen, aud>>
See(m, d) == /\ m \in old /\ Wait /\ d \notin seen[m] /\ count[d] = 0
             /\ seen' = [seen EXCEPT ![m] = @ \cup {d}]
             /\ UNCHANGED <<ptr, mapped, opened, old, latest, want, late, aud>>
Unmap(m) == /\ m \in old /\ (Wait => seen[m] = Devices)
            /\ mapped' = mapped \ {m} /\ old' = old \ {m}
            /\ ptr' = IF ptr = m THEN 0 ELSE ptr
            /\ UNCHANGED <<opened, seen, latest, want, late, aud>>
Open == /\ ptr = 0 /\ opened < Maps
        /\ opened' = opened + 1 /\ ptr' = opened + 1 /\ mapped' = mapped \cup {opened + 1}
        /\ UNCHANGED <<old, seen, latest, want, late, aud>>

Next == \/ Ask \/ Tick \/ Retire \/ Open
        \/ \E m \in 1..Maps : Unmap(m) \/ \E d \in Devices : See(m, d)
        \/ \E t \in Threads : Audio(t)
(* Ask has no fairness. A device is found at count 0 if it is there again and again. *)
Fair == /\ WF_vars(Tick) /\ WF_vars(Retire) /\ WF_vars(Open)
        /\ \A m \in 1..Maps : WF_vars(Unmap(m)) /\ \A d \in Devices : SF_vars(See(m, d))
Spec == Init /\ [][Next]_vars /\ Fair /\ \A t \in Threads : WF_vars(Audio(t))
(* Operation 1 may stop for ever. *)
SpecStuck == Init /\ [][Next]_vars /\ Fair /\ \A t \in Threads \ {1} : WF_vars(Audio(t))

Safe == \A t \in Threads : (at[t] = "touch" /\ use[t] # 0) => use[t] \in mapped
Bounded == Cardinality(mapped) <= Limit + 1
Freed == \A m \in 1..Maps : (m \in old) ~> (m \notin old)
GoesOn == want ~> (~want \/ ptr = 0 \/ Cardinality(old) = Limit)
NeverOverlap == ~(ptr # 0 /\ \E t \in Threads : at[t] = "touch" /\ use[t] \in old)
NeverFull == Cardinality(old) < Limit
=============================================================================
