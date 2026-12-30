------------------------------ MODULE Scheduler -----------------------------
CONSTANT Priority
VARIABLES acked, preparing, pending, switched, fillBit
vars == <<acked, preparing, pending, switched, fillBit>>

Init ==
  /\ acked = FALSE /\ preparing = FALSE /\ pending = TRUE
  /\ switched = FALSE /\ fillBit = FALSE

Ack ==
  /\ ~acked /\ acked' = TRUE
  /\ UNCHANGED <<preparing, pending, switched, fillBit>>
Fill ==
  /\ pending /\ ~preparing /\ (~Priority \/ ~acked)
  /\ fillBit' = ~fillBit
  /\ UNCHANGED <<acked, preparing, pending, switched>>
Begin ==
  /\ pending /\ acked /\ ~preparing
  /\ preparing' = TRUE
  /\ UNCHANGED <<acked, pending, switched, fillBit>>
Publish ==
  /\ pending /\ preparing
  /\ pending' = FALSE /\ preparing' = FALSE /\ switched' = TRUE
  /\ UNCHANGED <<acked, fillBit>>

Worker == Fill \/ Begin \/ Publish
Next == Ack \/ Worker
Spec == Init /\ [][Next]_vars /\ WF_vars(Ack) /\ WF_vars(Worker)
EventuallySwitched == <>switched
=============================================================================
