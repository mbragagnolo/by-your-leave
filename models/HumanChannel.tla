---------------------------- MODULE HumanChannel ----------------------------
(***************************************************************************)
(* The human channel of by-your-leave (crates/by-your-leave/src/human/     *)
(* pipe.rs): Server::run's accept loop, the serve threads, two CLI clients *)
(* (connect_pipe) and Server::drop, over a model of Win32 named pipes.     *)
(*                                                                         *)
(* A pipe instance, as the client side sees it:                            *)
(*   "none"  not created, or its server handle closed                      *)
(*   "free"  created, no client: a client's open takes it                  *)
(*   "conn"  a client has it open                                          *)
(*   "gone"  the client closed it; the server handle is still open         *)
(* An open takes a "free" instance; with none free but some instance       *)
(* existing it fails ERROR_PIPE_BUSY; with no instance, FILE_NOT_FOUND.    *)
(*                                                                         *)
(* GoneConnect is the one Win32 behavior the code depends on and does not  *)
(* state: ConnectNamedPipe called on an instance whose client already      *)
(* connected and closed. "fails" = it returns at once (ERROR_NO_DATA);     *)
(* "blocks" = it waits for a new client.                                   *)
(*                                                                         *)
(* Version "now" is the code since 20d715f (B-72). "preB72" is the code    *)
(* before it: the next instance made only after the hand-off, and one      *)
(* wake in Drop. Checking it shows the model can find B-72's two bugs.     *)
(*                                                                         *)
(* models.toml lists the configs and the result each must give; run them  *)
(* with `python tools/check-models.py`. Change this model with pipe.rs.    *)
(***************************************************************************)
EXTENDS Integers, FiniteSets, TLC

CONSTANTS MaxInst, Clients, GoneConnect, DropAfterClients, Version

(* --algorithm channel
variables
  inst = [i \in 1..MaxInst |-> IF i = 1 THEN "free" ELSE "none"],
  nextId = 2,            \* run(): the first instance exists before the loop
  stop = FALSE,          \* Server.stop
  served = {},           \* instances handed to a serve thread
  falseNotFound = FALSE, \* a client told "no kernel" while one runs (B-72)
  exhausted = FALSE;     \* the model ran out of instance ids

define
  Free == {i \in 1..MaxInst : inst[i] = "free"}
  Exists == {i \in 1..MaxInst : inst[i] # "none"}
  AcceptEnded == pc[10] = "Done"   \* JoinHandle::is_finished (ids: accept 10, servers 11, drop 12, clients 1..Clients)
end define;

\* Server::run's thread.
fair process accept = 10
variables instance = 1, conn = 0, listening = FALSE, ok = FALSE;
begin
Loop:
  while TRUE do
    \* let conn = match instance.take() { Some(c) => c, None => create? }
    Take:
      if instance = 0 then
        if nextId <= MaxInst then
          inst[nextId] := "free"; conn := nextId; nextId := nextId + 1;
        else
          exhausted := TRUE; goto Ended;    \* Err(_) => return
        end if;
      else
        conn := instance; instance := 0;
      end if;
    \* ConnectNamedPipe(raw, None): the call begins.
    Connect:
      if inst[conn] = "free" then
        listening := TRUE;                  \* no client yet: it waits
      elsif inst[conn] = "conn" then
        listening := FALSE; ok := TRUE;     \* ERROR_PIPE_CONNECTED
      else
        \* the client came and went before the call
        if GoneConnect = "blocks" then
          listening := TRUE;                \* waits for a client that never comes
        else
          listening := FALSE; ok := FALSE;  \* ERROR_NO_DATA: Err(_) => continue
        end if;
      end if;
    \* ...the call returns.
    Returned:
      if listening then
        await inst[conn] = "conn" \/ (inst[conn] = "gone" /\ GoneConnect = "fails");
        ok := TRUE;
      end if;
    \* if flag.load() { return; }  (conn drops with the thread)
    Check:
      if stop then
        inst[conn] := "none"; goto Ended;
      end if;
    \* instance = create_instance_with(...).ok();  (B-72: before this one can close)
    MakeNext:
      if Version = "preB72" then
        instance := 0;                      \* made at the next Take, after the hand-off
      elsif nextId <= MaxInst then
        inst[nextId] := "free"; instance := nextId; nextId := nextId + 1;
      else
        exhausted := TRUE; instance := 0;
      end if;
    \* match connected { Ok | PIPE_CONNECTED => spawn serve, Err => continue (conn drops) }
    Hand:
      if ok then
        served := served \cup {conn};
      else
        inst[conn] := "none";
      end if;
  end while;
Ended:
  skip;
end process;

\* serve_connection: read_line returns Ok(0) once the client has closed,
\* and the thread drops its handle.
fair process servers = 11
begin
Serve:
  while TRUE do
    with i \in {j \in served : inst[j] = "gone"} do
      inst[i] := "none"; served := served \ {i};
    end with;
  end while;
end process;

\* The test's `byleave policy` runs: connect_pipe, one request, wait for the
\* reply (only a serve thread answers), close.
fair process client \in 1..Clients
variables mine = 0;
begin
Open:
  while mine = 0 do
    if Free # {} then
      with i \in Free do inst[i] := "conn"; mine := i; end with;
    elsif Exists = {} then
      \* FILE_NOT_FOUND: "no kernel is running"
      if ~AcceptEnded /\ ~stop then falseNotFound := TRUE; end if;
      mine := -1;
    end if;
    \* else ERROR_PIPE_BUSY: WaitNamedPipeW(2000), try again
  end while;
Close:
  if mine > 0 then
    await mine \in served \/ inst[mine] = "none";   \* answered, or the server let go
    if inst[mine] = "conn" then inst[mine] := "gone"; end if;
  end if;
end process;

\* Server::drop.
fair process drop = 12
variables w = 0, broke = FALSE;
begin
Start:
  await DropAfterClients => \A c \in 1..Clients : pc[c] = "Done";
  stop := TRUE;
\* while !thread.is_finished() { match wake() { BUSY => wait, retry; _ => break } }
Wake:
  while ~AcceptEnded /\ ~broke do
    if Free # {} then
      with i \in Free do inst[i] := "conn"; w := i; end with;
      broke := TRUE;
    elsif Exists = {} then
      broke := TRUE;                        \* "the loop has already stopped"
    elsif Version = "preB72" then
      broke := TRUE;                        \* one try: busy, and it gives up
    end if;
  end while;
\* The wake's File drops at the end of the match arm.
WakeDrops:
  if w > 0 /\ inst[w] = "conn" then inst[w] := "gone"; end if;
\* let _ = thread.join();
Join:
  await AcceptEnded;
end process;

end algorithm; *)

\* BEGIN TRANSLATION
VARIABLES inst, nextId, stop, served, falseNotFound, exhausted, pc

(* define statement *)
Free == {i \in 1..MaxInst : inst[i] = "free"}
Exists == {i \in 1..MaxInst : inst[i] # "none"}
AcceptEnded == pc[10] = "Done"

VARIABLES instance, conn, listening, ok, mine, w, broke

vars == << inst, nextId, stop, served, falseNotFound, exhausted, pc, instance, 
           conn, listening, ok, mine, w, broke >>

ProcSet == {10} \cup {11} \cup (1..Clients) \cup {12}

Init == (* Global variables *)
        /\ inst = [i \in 1..MaxInst |-> IF i = 1 THEN "free" ELSE "none"]
        /\ nextId = 2
        /\ stop = FALSE
        /\ served = {}
        /\ falseNotFound = FALSE
        /\ exhausted = FALSE
        (* Process accept *)
        /\ instance = 1
        /\ conn = 0
        /\ listening = FALSE
        /\ ok = FALSE
        (* Process client *)
        /\ mine = [self \in 1..Clients |-> 0]
        (* Process drop *)
        /\ w = 0
        /\ broke = FALSE
        /\ pc = [self \in ProcSet |-> CASE self = 10 -> "Loop"
                                        [] self = 11 -> "Serve"
                                        [] self \in 1..Clients -> "Open"
                                        [] self = 12 -> "Start"]

Loop == /\ pc[10] = "Loop"
        /\ pc' = [pc EXCEPT ![10] = "Take"]
        /\ UNCHANGED << inst, nextId, stop, served, falseNotFound, exhausted, 
                        instance, conn, listening, ok, mine, w, broke >>

Take == /\ pc[10] = "Take"
        /\ IF instance = 0
              THEN /\ IF nextId <= MaxInst
                         THEN /\ inst' = [inst EXCEPT ![nextId] = "free"]
                              /\ conn' = nextId
                              /\ nextId' = nextId + 1
                              /\ pc' = [pc EXCEPT ![10] = "Connect"]
                              /\ UNCHANGED exhausted
                         ELSE /\ exhausted' = TRUE
                              /\ pc' = [pc EXCEPT ![10] = "Ended"]
                              /\ UNCHANGED << inst, nextId, conn >>
                   /\ UNCHANGED instance
              ELSE /\ conn' = instance
                   /\ instance' = 0
                   /\ pc' = [pc EXCEPT ![10] = "Connect"]
                   /\ UNCHANGED << inst, nextId, exhausted >>
        /\ UNCHANGED << stop, served, falseNotFound, listening, ok, mine, w, 
                        broke >>

Connect == /\ pc[10] = "Connect"
           /\ IF inst[conn] = "free"
                 THEN /\ listening' = TRUE
                      /\ ok' = ok
                 ELSE /\ IF inst[conn] = "conn"
                            THEN /\ listening' = FALSE
                                 /\ ok' = TRUE
                            ELSE /\ IF GoneConnect = "blocks"
                                       THEN /\ listening' = TRUE
                                            /\ ok' = ok
                                       ELSE /\ listening' = FALSE
                                            /\ ok' = FALSE
           /\ pc' = [pc EXCEPT ![10] = "Returned"]
           /\ UNCHANGED << inst, nextId, stop, served, falseNotFound, 
                           exhausted, instance, conn, mine, w, broke >>

Returned == /\ pc[10] = "Returned"
            /\ IF listening
                  THEN /\ inst[conn] = "conn" \/ (inst[conn] = "gone" /\ GoneConnect = "fails")
                       /\ ok' = TRUE
                  ELSE /\ TRUE
                       /\ ok' = ok
            /\ pc' = [pc EXCEPT ![10] = "Check"]
            /\ UNCHANGED << inst, nextId, stop, served, falseNotFound, 
                            exhausted, instance, conn, listening, mine, w, 
                            broke >>

Check == /\ pc[10] = "Check"
         /\ IF stop
               THEN /\ inst' = [inst EXCEPT ![conn] = "none"]
                    /\ pc' = [pc EXCEPT ![10] = "Ended"]
               ELSE /\ pc' = [pc EXCEPT ![10] = "MakeNext"]
                    /\ inst' = inst
         /\ UNCHANGED << nextId, stop, served, falseNotFound, exhausted, 
                         instance, conn, listening, ok, mine, w, broke >>

MakeNext == /\ pc[10] = "MakeNext"
            /\ IF Version = "preB72"
                  THEN /\ instance' = 0
                       /\ UNCHANGED << inst, nextId, exhausted >>
                  ELSE /\ IF nextId <= MaxInst
                             THEN /\ inst' = [inst EXCEPT ![nextId] = "free"]
                                  /\ instance' = nextId
                                  /\ nextId' = nextId + 1
                                  /\ UNCHANGED exhausted
                             ELSE /\ exhausted' = TRUE
                                  /\ instance' = 0
                                  /\ UNCHANGED << inst, nextId >>
            /\ pc' = [pc EXCEPT ![10] = "Hand"]
            /\ UNCHANGED << stop, served, falseNotFound, conn, listening, ok, 
                            mine, w, broke >>

Hand == /\ pc[10] = "Hand"
        /\ IF ok
              THEN /\ served' = (served \cup {conn})
                   /\ inst' = inst
              ELSE /\ inst' = [inst EXCEPT ![conn] = "none"]
                   /\ UNCHANGED served
        /\ pc' = [pc EXCEPT ![10] = "Loop"]
        /\ UNCHANGED << nextId, stop, falseNotFound, exhausted, instance, conn, 
                        listening, ok, mine, w, broke >>

Ended == /\ pc[10] = "Ended"
         /\ TRUE
         /\ pc' = [pc EXCEPT ![10] = "Done"]
         /\ UNCHANGED << inst, nextId, stop, served, falseNotFound, exhausted, 
                         instance, conn, listening, ok, mine, w, broke >>

accept == Loop \/ Take \/ Connect \/ Returned \/ Check \/ MakeNext \/ Hand
             \/ Ended

Serve == /\ pc[11] = "Serve"
         /\ \E i \in {j \in served : inst[j] = "gone"}:
              /\ inst' = [inst EXCEPT ![i] = "none"]
              /\ served' = served \ {i}
         /\ pc' = [pc EXCEPT ![11] = "Serve"]
         /\ UNCHANGED << nextId, stop, falseNotFound, exhausted, instance, 
                         conn, listening, ok, mine, w, broke >>

servers == Serve

Open(self) == /\ pc[self] = "Open"
              /\ IF mine[self] = 0
                    THEN /\ IF Free # {}
                               THEN /\ \E i \in Free:
                                         /\ inst' = [inst EXCEPT ![i] = "conn"]
                                         /\ mine' = [mine EXCEPT ![self] = i]
                                    /\ UNCHANGED falseNotFound
                               ELSE /\ IF Exists = {}
                                          THEN /\ IF ~AcceptEnded /\ ~stop
                                                     THEN /\ falseNotFound' = TRUE
                                                     ELSE /\ TRUE
                                                          /\ UNCHANGED falseNotFound
                                               /\ mine' = [mine EXCEPT ![self] = -1]
                                          ELSE /\ TRUE
                                               /\ UNCHANGED << falseNotFound, 
                                                               mine >>
                                    /\ inst' = inst
                         /\ pc' = [pc EXCEPT ![self] = "Open"]
                    ELSE /\ pc' = [pc EXCEPT ![self] = "Close"]
                         /\ UNCHANGED << inst, falseNotFound, mine >>
              /\ UNCHANGED << nextId, stop, served, exhausted, instance, conn, 
                              listening, ok, w, broke >>

Close(self) == /\ pc[self] = "Close"
               /\ IF mine[self] > 0
                     THEN /\ mine[self] \in served \/ inst[mine[self]] = "none"
                          /\ IF inst[mine[self]] = "conn"
                                THEN /\ inst' = [inst EXCEPT ![mine[self]] = "gone"]
                                ELSE /\ TRUE
                                     /\ inst' = inst
                     ELSE /\ TRUE
                          /\ inst' = inst
               /\ pc' = [pc EXCEPT ![self] = "Done"]
               /\ UNCHANGED << nextId, stop, served, falseNotFound, exhausted, 
                               instance, conn, listening, ok, mine, w, broke >>

client(self) == Open(self) \/ Close(self)

Start == /\ pc[12] = "Start"
         /\ DropAfterClients => \A c \in 1..Clients : pc[c] = "Done"
         /\ stop' = TRUE
         /\ pc' = [pc EXCEPT ![12] = "Wake"]
         /\ UNCHANGED << inst, nextId, served, falseNotFound, exhausted, 
                         instance, conn, listening, ok, mine, w, broke >>

Wake == /\ pc[12] = "Wake"
        /\ IF ~AcceptEnded /\ ~broke
              THEN /\ IF Free # {}
                         THEN /\ \E i \in Free:
                                   /\ inst' = [inst EXCEPT ![i] = "conn"]
                                   /\ w' = i
                              /\ broke' = TRUE
                         ELSE /\ IF Exists = {}
                                    THEN /\ broke' = TRUE
                                    ELSE /\ IF Version = "preB72"
                                               THEN /\ broke' = TRUE
                                               ELSE /\ TRUE
                                                    /\ broke' = broke
                              /\ UNCHANGED << inst, w >>
                   /\ pc' = [pc EXCEPT ![12] = "Wake"]
              ELSE /\ pc' = [pc EXCEPT ![12] = "WakeDrops"]
                   /\ UNCHANGED << inst, w, broke >>
        /\ UNCHANGED << nextId, stop, served, falseNotFound, exhausted, 
                        instance, conn, listening, ok, mine >>

WakeDrops == /\ pc[12] = "WakeDrops"
             /\ IF w > 0 /\ inst[w] = "conn"
                   THEN /\ inst' = [inst EXCEPT ![w] = "gone"]
                   ELSE /\ TRUE
                        /\ inst' = inst
             /\ pc' = [pc EXCEPT ![12] = "Join"]
             /\ UNCHANGED << nextId, stop, served, falseNotFound, exhausted, 
                             instance, conn, listening, ok, mine, w, broke >>

Join == /\ pc[12] = "Join"
        /\ AcceptEnded
        /\ pc' = [pc EXCEPT ![12] = "Done"]
        /\ UNCHANGED << inst, nextId, stop, served, falseNotFound, exhausted, 
                        instance, conn, listening, ok, mine, w, broke >>

drop == Start \/ Wake \/ WakeDrops \/ Join

Next == accept \/ servers \/ drop
           \/ (\E self \in 1..Clients: client(self))

Spec == /\ Init /\ [][Next]_vars
        /\ WF_vars(accept)
        /\ WF_vars(servers)
        /\ \A self \in 1..Clients : WF_vars(client(self))
        /\ WF_vars(drop)

\* END TRANSLATION

\* No client is told "no kernel is running" while the kernel runs (B-72).
NoFalseNotFound == ~falseNotFound
\* The bound on instance ids is large enough for every behavior checked.
NeverExhausted == ~exhausted
\* Server::drop returns: its join is not left waiting on the accept loop.
DropEnds == <>(pc[12] = "Done")
=============================================================================
