defmodule CueSprocket.SessionTest do
  use ExUnit.Case, async: true
  alias CueSprocket.Session

  defmodule Counter do
    @behaviour CueSprocket.Package
    def slug, do: "counter"
    def name, do: "Counter"
    def version, do: 1
    def description, do: nil
    def default_theme_slug, do: nil
    def theme(_, _), do: %{}
    def media_manifest(_, _), do: %{}
    def demo_actions, do: []
    def initial_state(_), do: %{count: 0}
    def presentation(state, _), do: state
    def handle_interaction(_, %{batch: true}, _), do: {:ok, %{state: %{count: 1},
      scene_intents: List.duplicate(%{duration_ms: 100}, 3)}}
    def handle_interaction(_, %{intent: intent}, _), do: {:ok, %{state: %{count: 99}, scene_intents: [intent]}}
    def handle_interaction(_, %{bad: true}, _), do: {:ok, %{state: 7}}
    def handle_interaction(state, %{tap: true}, ctx) do
      {:ok, %{state: %{count: state.count + 1},
              scene_intents: [%{duration_ms: 40, start_at_server_ms: ctx.now_ms + 10}]}}
    end
    def handle_interaction(_, _, _), do: :ignore
  end

  @tag :tmp_dir
  test "accepted progress survives repeated restarts and rejected taps", %{tmp_dir: dir} do
    clock = :atomics.new(1, [])
    opts = [package: Counter, store_path: Path.join(dir, "model.dets"),
            clock: fn -> :atomics.get(clock, 1) end]
    for block <- 0..7 do
      {:ok, station} = Session.start_link(opts)
      if block > 0 do
        assert {:ok, %{count: count}} = Session.progress(station, "first")
        assert count == block * 5
      end
      for step <- 1..5 do
        :atomics.add(clock, 1, 1000)
        assert {:ok, _} = Session.tap_tag(station, "first", %{tap: true})
        assert {:error, _} = Session.tap_tag(station, "first", %{tap: true})
        assert {:ok, %{count: count}} = Session.progress(station, "first")
        assert count == block * 5 + step
      end
      GenServer.stop(station)
    end
  end

  setup do
    time = :atomics.new(1, [])
    pid = start_supervised!({Session, package: Counter, clock: fn -> :atomics.get(time, 1) end})
    %{pid: pid, time: time}
  end

  test "invalid cues cannot reserve the station or change progress", %{pid: p} do
    for bad <- [nil, %{}, %{duration_ms: 600_001}, %{duration_ms: 10, policy: "typo"}, %{duration_ms: -1}, %{duration_ms: 1, start_at_server_ms: "bad"}] do
      assert {:error, :invalid_scene_intent} = Session.tap_tag(p, "a", %{intent: bad})
      assert :error = Session.progress(p, "a")
    end
  end

  test "open policies pass events to the package until an exclusive cue starts", %{pid: p} do
    for policy <- ["interactive", "interruptible", "nonblocking"] do
      assert {:ok, _} = Session.tap_tag(p, "a", %{intent: %{duration_ms: 50, policy: policy}})
      assert %{busy: false} = Session.status(p)
    end
    assert {:ok, _} = Session.tap_tag(p, "a", %{tap: true})
    assert %{busy: true} = Session.status(p)
  end

  @tag :tmp_dir
  test "restart reconciles only contiguous receipts for this batch", %{tmp_dir: dir} do
    opts = [package: Counter, delivery: :confirmed, store_path: Path.join(dir, "multi.dets")]
    {:ok, first} = Session.start_link(opts)
    assert {:ok, %{delivery_id: id}} = Session.tap_tag(first, "a", %{batch: true})
    assert {:error, :out_of_order} = Session.acknowledge(first, id, 1)
    assert :ok = Session.acknowledge(first, id, 0)
    assert :ok = Session.acknowledge(first, id, 0)
    GenServer.stop(first)
    {:ok, second} = Session.start_link([completed_scenes: %{id => [2], "old" => [1]}] ++ opts)
    assert %{next_index: 1} = Session.pending(second)
    GenServer.stop(second)
    {:ok, third} = Session.start_link([completed_scenes: %{id => [1, 2]}] ++ opts)
    assert nil == Session.pending(third)
    assert {:error, :stale_delivery} = Session.acknowledge(third, id, 2)
    GenServer.stop(third)
    {:ok, last} = Session.start_link(opts)
    assert nil == Session.pending(last)
    assert {:ok, %{count: 1}} = Session.progress(last, "a")
    GenServer.stop(last)
  end

  @tag :tmp_dir
  test "pending scenes survive restart and only their id can release the station", %{tmp_dir: dir} do
    opts = [package: Counter, delivery: :confirmed, store_path: Path.join(dir, "confirmed.dets")]
    {:ok, p} = Session.start_link(opts)
    assert {:error, :invalid_scene_intent} =
      Session.tap_tag(p, "a", %{intent: %{duration_ms: 50, policy: "interactive"}})
    assert {:ok, %{delivery_id: id}} = Session.tap_tag(p, "a", %{tap: true})
    GenServer.stop(p)
    {:ok, restored} = Session.start_link(opts)
    assert %{id: ^id, player: "a", scenes: [_]} = Session.pending(restored)
    assert {:error, :delivery_pending} = Session.tap_tag(restored, "a", %{tap: true})
    assert {:error, :stale_delivery} = Session.resolve(restored, "other", :completed)
    assert :ok = Session.resolve(restored, id, :completed)
    GenServer.stop(restored)
    {:ok, final} = Session.start_link(opts)
    assert nil == Session.pending(final)
    assert {:ok, %{count: 1}} = Session.progress(final, "a")
    GenServer.stop(final)
  end

  test "phone and tag share one player and preserve progress through pause", %{pid: p, time: t} do
    assert {:ok, %{count: 0}} = Session.claim(p, "a", :phone)
    assert {:error, :occupied} = Session.claim(p, "b", :rfid)
    assert {:ok, %{state: %{count: 1}}} = Session.interact(p, "a", %{tap: true})
    assert :ok = Session.mode(p, "a", :entertainment)
    :atomics.put(t, 1, 8_000_000)
    assert {:error, :paused} = Session.interact(p, "a", %{tap: true})
    assert {:error, :mode_access_denied} = Session.mode(p, "b", :auto)
    assert :ok = Session.mode(p, "a", :auto)
    assert {:ok, %{count: 1}} = Session.claim(p, "a", :rfid)
  end

  test "invalid, ignored and early events cannot advance progress", %{pid: p, time: t} do
    Session.claim(p, "a", :rfid)
    assert :ignore = Session.interact(p, "a", %{})
    assert {:error, _} = Session.interact(p, "a", %{bad: true})
    assert {:error, :not_owner} = Session.interact(p, "b", %{tap: true})
    assert {:ok, _} = Session.interact(p, "a", %{tap: true})
    :atomics.put(t, 1, 49)
    assert {:error, :show_scene_in_progress} = Session.interact(p, "a", %{tap: true})
    :atomics.put(t, 1, 50)
    assert {:ok, %{state: %{count: 2}}} = Session.interact(p, "a", %{tap: true})
  end

  test "expired claims are not revived by a mode change", %{pid: p, time: t} do
    Session.claim(p, "a", :rfid)
    :atomics.put(t, 1, 7_200_000)
    assert %{mode: :entertainment, claimed: false} = Session.status(p)
    assert :ok = Session.mode(p, :admin, :entertainment)
    assert :ok = Session.mode(p, :admin, :quest)
    assert {:ok, %{count: 0}} = Session.claim(p, "b", :phone)
  end

  test "a rejected first tap cannot reserve a station", %{pid: p} do
    assert :ignore = Session.tap_tag(p, "a", %{})
    assert {:error, _} = Session.tap_tag(p, "a", %{bad: true})
    assert %{claimed: false} = Session.status(p)
    assert :error = Session.progress(p, "a")
    assert {:ok, _} = Session.tap_tag(p, "b", %{tap: true})
  end

  test "tickets rotate, expire and revoke", %{pid: p, time: time} do
    {:ok, first} = Session.issue_ticket(p, "a")
    {:ok, current} = Session.issue_ticket(p, "a")
    assert {:error, :invalid_ticket} = Session.tap_phone(p, first, %{tap: true})
    assert {:error, :invalid_ticket} = Session.tap_phone(p, nil, %{})
    assert {:ok, _} = Session.tap_phone(p, current, %{tap: true})
    :atomics.put(time, 1, 43_200_000)
    assert {:error, :invalid_ticket} = Session.tap_phone(p, current, %{tap: true})
    {:ok, fresh} = Session.issue_ticket(p, "a")
    assert :ok = Session.revoke_ticket(p, "a")
    assert {:error, :invalid_ticket} = Session.tap_phone(p, fresh, %{tap: true})
  end

  @tag :tmp_dir
  test "restart restores owner, pause, cue deadline and ticket", %{tmp_dir: dir, time: time, pid: other} do
    opts = [package: Counter, store_path: Path.join(dir, "station.dets"),
            clock: fn -> :atomics.get(time, 1) end]
    {:ok, p} = Session.start_link(opts)
    {:ok, ticket} = Session.issue_ticket(p, "a")
    assert {:error, :invalid_ticket} = Session.tap_phone(other, ticket, %{})
    assert {:ok, %{state: %{count: 1}}} = Session.tap_tag(p, "a", %{tap: true})
    :ok = Session.mode(p, "a", :entertainment)
    GenServer.stop(p)
    {:ok, restored} = Session.start_link(opts)
    assert %{claimed: true, mode: :entertainment} = Session.status(restored)
    assert {:error, :paused} = Session.tap_phone(restored, ticket, %{tap: true})
    assert :ok = Session.mode(restored, "a", :quest)
    assert {:error, :occupied} = Session.tap_tag(restored, "b", %{tap: true})
    assert {:error, :show_scene_in_progress} = Session.tap_phone(restored, ticket, %{tap: true})
    :atomics.put(time, 1, 50)
    assert {:ok, %{state: %{count: 2}}} = Session.tap_phone(restored, ticket, %{tap: true})
    GenServer.stop(restored)
  end
end
