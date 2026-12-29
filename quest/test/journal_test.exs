defmodule CueSprocket.JournalTest do
  use ExUnit.Case, async: true
  alias CueSprocket.Session
  alias CueSprocket.SessionTest.Counter
  @moduletag :tmp_dir

  setup %{tmp_dir: dir} do
    path = Path.join(dir, "station.dets")
    %{opts: [package: Counter, store_path: path], path: path}
  end

  defp table(pid), do: :sys.get_state(pid).store.table

  test "a change contains only the affected player and metadata", %{opts: opts} do
    seed = for i <- 1..1000, into: %{}, do: {Integer.to_string(i), %{count: i}}
    {:ok, p} = Session.start_link([progress: seed] ++ opts)
    {:ok, _} = Session.claim(p, "1", :rfid)
    {:ok, _} = Session.interact(p, "1", %{tap: true})
    {:ok, ticket} = Session.issue_ticket(p, "1")
    :ok = Session.revoke_ticket(p, "1")
    t = table(p)
    [checkpoint] = :dets.lookup(t, :station)
    [delta] = :dets.lookup(t, {:change, 1})
    assert {_, _, _, players} = delta
    assert players == %{"1" => %{count: 2}}
    assert :erlang.external_size(delta) * 50 < :erlang.external_size(checkpoint)
    assert [{_, _, %{ticket_delta: removed}, none}] = :dets.lookup(t, {:change, 3})
    assert removed == %{:crypto.hash(:sha256, ticket) => nil} and none == %{}
    GenServer.stop(p)
    {:ok, restored} = Session.start_link(opts)
    assert {:ok, %{count: 2}} = Session.progress(restored, "1")
    assert {:ok, %{count: 1000}} = Session.progress(restored, "1000")
    assert {:error, :invalid_ticket} = Session.tap_phone(restored, ticket, %{})
    GenServer.stop(restored)
  end

  test "bounded checkpoint rollover ignores stale slots after process death", %{opts: opts} do
    {:ok, pid} = Session.start_link(opts)
    {:ok, _} = Session.claim(pid, "a", :rfid)
    for _ <- 1..98, do: Session.issue_ticket(pid, "a")
    assert :dets.info(table(pid), :size) <= 33
    {:ok, token} = Session.issue_ticket(pid, "a")
    :ok = Session.mode(pid, "a", :entertainment)
    :ok = Session.mode(pid, "a", :auto)
    Process.unlink(pid)
    ref = Process.monitor(pid)
    Process.exit(pid, :kill)
    assert_receive {:DOWN, ^ref, :process, ^pid, :killed}, 1000
    {:ok, next} = Session.start_link(opts)
    assert {:ok, _} = Session.tap_phone(next, token, %{tap: true})
    GenServer.stop(next)
  end

  test "missing middle record stops recovery", %{opts: opts} do
    {:ok, pid} = Session.start_link(opts)
    for _ <- 1..3, do: Session.issue_ticket(pid, "a")
    :ok = :dets.delete(table(pid), {:change, 1})
    GenServer.stop(pid)
    assert {:error, :incomplete_journal} = GenServer.start(Session, opts)
  end

  defmodule Finisher do
    @behaviour CueSprocket.Package
    for {f, arity} <-
          CueSprocket.Package.behaviour_info(:callbacks) --
            CueSprocket.Package.behaviour_info(:optional_callbacks),
        f != :handle_interaction do
      args = Macro.generate_arguments(arity, __MODULE__)
      defdelegate unquote(f)(unquote_splicing(args)), to: Counter
    end

    def handle_interaction(_, _, _), do: {:ok, %{state: %{"quest" => %{"status" => "completed"}}}}
  end

  test "a first phone tap can finish a quest and release ownership in one update", %{opts: opts} do
    opts = Keyword.put(opts, :package, Finisher)
    {:ok, p} = Session.start_link(opts)
    {:ok, ticket} = Session.issue_ticket(p, "finalist")
    assert {:ok, _} = Session.tap_phone(p, ticket, %{})
    assert %{claimed: false} = Session.status(p)
    GenServer.stop(p)
    {:ok, p} = Session.start_link(opts)
    assert {:error, :completed} = Session.claim(p, "finalist", :rfid)
    GenServer.stop(p)
  end

  test "three consecutive checkpoints preserve a confirmed batch and receipts", %{opts: opts} do
    opts = Keyword.put(opts, :delivery, :confirmed)
    {:ok, p} = Session.start_link(opts)
    {:ok, %{delivery_id: id}} = Session.tap_tag(p, "a", %{batch: true})
    for _ <- 1..100, do: Session.issue_ticket(p, "a")
    :ok = Session.acknowledge(p, id, 0)
    slot = :sys.get_state(p).store.slot
    [{_, _, delta, _}] = :dets.lookup(table(p), {:change, slot})
    assert delta == %{cursor: {id, 0, 1}}
    GenServer.stop(p)
    {:ok, p} = Session.start_link(Keyword.put(opts, :completed_scenes, %{id => [1]}))
    assert %{next_index: 2} = Session.pending(p)
    GenServer.stop(p)
    {:ok, p} = Session.start_link(opts)
    assert %{next_index: 2} = Session.pending(p)
    :ok = Session.acknowledge(p, id, 2)
    GenServer.stop(p)
  end

  test "opening under the wrong mode cannot replace the original data", %{opts: opts} do
    {:ok, p} = Session.start_link(opts)
    {:ok, _} = Session.claim(p, "owner", :rfid)
    GenServer.stop(p)

    assert {:error, :incompatible_station} =
             GenServer.start(Session, Keyword.put(opts, :delivery, :confirmed))

    {:ok, p} = Session.start_link(opts)
    assert {:ok, %{count: 0}} = Session.progress(p, "owner")
    GenServer.stop(p)
  end

  test "ticket indexes survive replay and purge only expired entries", %{opts: opts} do
    {:ok, clock} = Agent.start_link(fn -> 0 end)
    opts = Keyword.put(opts, :clock, fn -> Agent.get(clock, & &1) end)
    {:ok, p} = Session.start_link(opts)
    for i <- 1..80, do: Session.issue_ticket(p, to_string(i))
    Agent.update(clock, fn _ -> 1 end)
    {:ok, ticket} = Session.issue_ticket(p, "1")
    slot = :sys.get_state(p).store.slot
    [{_, _, %{ticket_delta: delta}, _}] = :dets.lookup(table(p), {:change, slot})
    assert map_size(delta) == 2
    GenServer.stop(p)
    {:ok, p} = Session.start_link(opts)
    Agent.update(clock, fn _ -> 43_200_000 end)
    Session.issue_ticket(p, "new")
    assert map_size(:sys.get_state(p).tickets) == 2
    Session.revoke_ticket(p, "1")
    GenServer.stop(p)
    {:ok, p} = Session.start_link(opts)
    assert map_size(:sys.get_state(p).by_player) == 1
    assert {:error, :invalid_ticket} = Session.tap_phone(p, ticket, %{})
    GenServer.stop(p)
  end
end
