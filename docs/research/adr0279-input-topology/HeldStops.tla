----------------------------- MODULE HeldStops -----------------------------
(* Stops that a client sends as a command only (root ADR 0289,              *)
(* CommandOnlyStops). held is what the runtime keeps of them.               *)
(* They are not in the configuration, so a new graph has them only if they  *)
(* are laid over the configuration. Requests are single steps here; the     *)
(* steps inside a swap or a restart are in InputTopology.                   *)
EXTENDS Naturals, Sequences
CONSTANTS MaxReq,     \* bound of the exploration
          Overlay,    \* where the stops are laid over the configuration:
                      \* subset of {"reopen", "rebuild", "snap", "swap"}
          LayScene,   \* TRUE: a stop sent by command is also laid over a waiting scene
          DropRule,   \* "change" | "never": a change of the item ends the stop
          RefuseRule  \* "keep" | "drop": what a refused ON does to the stop
Ids == {1, 2}
VARIABLES conf,   \* configuration: [Ids -> {"on", "off", "none"}]
          held,   \* ids stopped by a command, not by the configuration
          g, q,   \* the graph, and the queue the audio thread takes from
          swap,   \* TRUE: a swap is queued; the control thread waits for it
          lost,   \* TRUE: the driver and the graph are lost
          scene, later,  \* the scene that waits, and the values received since
          last,   \* ghost: the last value asked for
          since,  \* ghost: ids that were asked for since the scene
          n
vars == <<conf, held, g, q, swap, lost, scene, later, last, since, n>>
Free == ~swap /\ n < MaxReq
Val(i, v) == [x \in Ids |-> IF x = i THEN v ELSE "keep"]
NoneYet == [x \in Ids |-> "none"]
Lay(site, cf, hd) == [i \in Ids |-> IF site \in Overlay /\ i \in hd /\ cf[i] = "on" THEN "off" ELSE cf[i]]
Apply(gr, x) == [i \in Ids |-> IF x[i] = "keep" THEN gr[i] ELSE x[i]]
RECURSIVE Run(_, _)
Run(gr, s) == IF s = <<>> THEN gr ELSE Run(Apply(gr, Head(s)), Tail(s))
Changed(cf) == {i \in Ids : cf[i] # conf[i]}
Kept(cf) == {i \in held : cf[i] # "none" /\ (DropRule = "never" \/ i \notin Changed(cf))}
(* While the graph is lost, nothing is queued. *)
Queue(s) == q' = IF lost THEN q ELSE q \o s

Init == /\ conf \in [Ids -> {"on", "off"}] /\ held = {} /\ g = conf /\ q = <<>>
        /\ swap = FALSE /\ lost = FALSE /\ scene = NoneYet /\ later = NoneYet
        /\ last = conf /\ since = {} /\ n = 0
(* SendCommand *)
Send(i, v) ==
  /\ Free /\ conf[i] # "none"
  /\ held' = IF v = "off" THEN IF conf[i] = "on" THEN held \cup {i} ELSE held ELSE held \ {i}
  /\ Queue(<<Val(i, v)>>) /\ last' = [last EXCEPT ![i] = v]
  /\ later' = IF scene = NoneYet \/ ~LayScene THEN later
              ELSE [later EXCEPT ![i] = IF v = "off" THEN "off" ELSE "none"]
  /\ since' = since \cup {i} /\ n' = n + 1 /\ UNCHANGED <<conf, g, swap, lost, scene>>
(* An ON that is refused, for want of places or for another reason. The     *)
(* client is told, so the stop is still the last value. With "keep" this is *)
(* no step at all.                                                          *)
RefusedOn(i) == /\ RefuseRule = "drop" /\ Free /\ i \in held
                /\ held' = held \ {i} /\ n' = n + 1
                /\ UNCHANGED <<conf, g, q, swap, lost, scene, later, last, since>>
(* A change of the configuration that needs only commands. *)
Set(i, v) ==
  /\ Free /\ conf[i] \notin {"none", v}
  /\ LET cf == [conf EXCEPT ![i] = v] IN conf' = cf /\ held' = Kept(cf)
  /\ Queue(<<Val(i, v)>>) /\ last' = [last EXCEPT ![i] = v]
  /\ later' = IF scene = NoneYet THEN later ELSE [later EXCEPT ![i] = v]
  /\ since' = since \cup {i} /\ n' = n + 1 /\ UNCHANGED <<g, swap, lost, scene>>
(* A change of the inputs: remove, add, or reselect (new, value unchanged). *)
Topology(i, v) ==
  /\ Free /\ scene = NoneYet
  /\ \/ v = "none" /\ conf[i] # "none"
     \/ v \in {"on", "off"} /\ conf[i] = "none"
     \/ v = conf[i] /\ v # "none"
  /\ LET cf == [conf EXCEPT ![i] = v]
         hd == Kept(cf) IN
     /\ conf' = cf /\ held' = hd
     /\ last' = [last EXCEPT ![i] = IF v = conf[i] THEN @ ELSE v]
     /\ IF lost THEN UNCHANGED <<g, q, swap>>
        ELSE \/ g' = Lay("reopen", cf, hd) /\ q' = <<>> /\ UNCHANGED swap
             \/ /\ q' = Append(q, [x \in Ids |-> IF x = i THEN Lay("swap", cf, hd)[x] ELSE "keep"])
                /\ swap' = TRUE /\ UNCHANGED g
  /\ n' = n + 1 /\ UNCHANGED <<lost, scene, later, since>>
Timeout == /\ swap /\ g' = Lay("reopen", conf, held) /\ q' = <<>> /\ swap' = FALSE
           /\ UNCHANGED <<conf, held, lost, scene, later, last, since, n>>
(* A snapshot of the configuration is queued, as today while the driver has *)
(* the graph.                                                               *)
Snapshot == /\ Free /\ ~lost /\ q' = Append(q, Lay("snap", conf, held))
            /\ n' = n + 1 /\ UNCHANGED <<conf, held, g, swap, lost, scene, later, last, since>>
(* A refused scene: its OFFs at once, the rest waits. *)
Refused(s) ==
  /\ Free /\ \A i \in Ids : (s[i] = "none") = (conf[i] = "none")
  /\ s # NoneYet
  /\ LET cf == [i \in Ids |-> IF s[i] = "off" THEN "off" ELSE conf[i]] IN
     /\ conf' = cf /\ held' = Kept(cf)
     /\ Queue(<<[i \in Ids |-> IF i \in Changed(cf) THEN "off" ELSE "keep"]>>)
     /\ last' = [i \in Ids |-> IF i \in Changed(cf) THEN "off" ELSE last[i]]
  /\ scene' = s /\ later' = NoneYet /\ since' = {}
  /\ n' = n + 1 /\ UNCHANGED <<g, swap, lost>>
Retry ==
  /\ ~swap /\ scene # NoneYet
  /\ LET cf == [i \in Ids |-> IF later[i] # "none" THEN later[i] ELSE scene[i]] IN
     /\ conf' = cf /\ held' = Kept(cf)
     /\ Queue(<<[i \in Ids |-> IF i \in Changed(cf) THEN cf[i] ELSE "keep"]>>)
     /\ last' = [i \in Ids |-> IF i \in Changed(cf) \ since THEN cf[i] ELSE last[i]]
  /\ scene' = NoneYet /\ later' = NoneYet /\ since' = {}
  /\ UNCHANGED <<g, swap, lost, n>>
Lose == /\ Free /\ ~lost /\ lost' = TRUE
        /\ n' = n + 1 /\ UNCHANGED <<conf, held, g, q, swap, scene, later, last, since>>
(* A new graph with a new queue: what was queued is gone. *)
Rebuild == /\ lost /\ lost' = FALSE /\ g' = Lay("rebuild", conf, held) /\ q' = <<>>
           /\ UNCHANGED <<conf, held, swap, scene, later, last, since, n>>
Take == /\ ~lost /\ q # <<>> /\ g' = Apply(g, Head(q)) /\ q' = Tail(q)
        /\ swap' = (swap /\ Tail(q) # <<>>)
        /\ UNCHANGED <<conf, held, lost, scene, later, last, since, n>>

Next == \/ \E i \in Ids : (\E v \in {"on", "off"} : Send(i, v) \/ Set(i, v))
                          \/ \E v \in {"on", "off", "none"} : Topology(i, v)
        \/ \E i \in Ids : RefusedOn(i)
        \/ \E s \in [Ids -> {"on", "off", "none"}] : Refused(s)
        \/ Timeout \/ Snapshot \/ Retry \/ Lose \/ Rebuild \/ Take
Spec == Init /\ [][Next]_vars
(* What the graph has once the queue is empty, which one block does. *)
Final == Run(g, q)
(* root ADR 0289, I3 *)
StopsHold == ~lost => \A i \in Ids : Final[i] = "on" => last[i] = "on"
(* A stop does not outlive its end. *)
StopsEnd == ~lost => \A i \in Ids : conf[i] = "on" /\ last[i] = "on" => Final[i] = "on"
=============================================================================
