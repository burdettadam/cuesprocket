defmodule CueSprocket.Session do
  @moduledoc """
  One process per station. Pass :store_path to persist local state. Only pass authenticated, host-resolved
  player keys. The host may persist returned progress independently of claims.
  Timestamps are server milliseconds. Pass a clock function for deterministic tests.
  """
  use GenServer

  alias CueSprocket.Store
  @lease 7_200_000
  @ticket_lifetime 43_200_000

  @doc "Issue only after host verification. Reissuing invalidates the previous ticket."
  def issue_ticket(pid, player) when is_binary(player) and player != "",
    do: GenServer.call(pid, {:issue, player})

  def revoke_ticket(pid, player) when is_binary(player),
    do: GenServer.call(pid, {:revoke, player})

  def tap_phone(pid, token, event) when is_binary(token) and byte_size(token) == 43 and is_map(event),
    do: GenServer.call(pid, {:tap, :crypto.hash(:sha256, token), event})
  def tap_phone(_, _, _), do: {:error, :invalid_ticket}

  def tap_tag(pid, player, event) when is_binary(player) and player != "" and is_map(event),
    do: GenServer.call(pid, {:scan, player, :rfid, event})

  def progress(pid, player) when is_binary(player), do: GenServer.call(pid, {:progress, player})

  def start_link(opts) do
    GenServer.start_link(__MODULE__, opts, Keyword.take(opts, [:name]))
  end

  def claim(pid, player, source) when source in [:phone, :rfid] and is_binary(player) and player != "",
    do: GenServer.call(pid, {:claim, player, source})

  def mode(pid, actor, mode) when mode in [:auto, :quest, :entertainment],
    do: GenServer.call(pid, {:mode, actor, mode})

  def interact(pid, player, event) when is_binary(player) and is_map(event),
    do: GenServer.call(pid, {:event, player, event})

  @doc "Read the unconfirmed batch after restart. Deduplicate dispatch by its id."
  def pending(pid), do: GenServer.call(pid, :pending)

  @doc "Persist the next scene index after an acknowledged effect. Duplicate receipts are harmless."
  def acknowledge(pid, id, index) when is_binary(id) and is_integer(index) and index >= 0,
    do: GenServer.call(pid, {:ack, id, index})

  @doc "Resolve a batch after completion or an explicit decision to skip it."
  def resolve(pid, id, outcome) when is_binary(id) and outcome in [:completed, :skipped],
    do: GenServer.call(pid, {:resolve, id, outcome})

  def status(pid), do: GenServer.call(pid, :status)

  @impl true
  def init(opts) do
    package = Keyword.fetch!(opts, :package)
    CueSprocket.Registry.new([package])
    delivery = Keyword.get(opts, :delivery, :immediate)
    if delivery not in [:immediate, :confirmed] or (delivery == :confirmed and not is_binary(opts[:store_path])) do
      raise ArgumentError, "confirmed delivery requires a station file"
    end
    base = %{delivery: delivery, pending: nil, package: package, tickets: %{}, mode: :auto, owner: nil, until: 0, busy: 0,
            clock: Keyword.get(opts, :clock, fn -> System.system_time(:millisecond) end),
            progress: Keyword.get(opts, :progress, %{})}
    case Store.open(opts[:store_path], base) do
      {:ok, state} -> recover(index_tickets(state), Keyword.get(opts, :completed_scenes, %{}))
      {:error, reason} -> {:stop, reason}
    end
  end

  # Only advance across contiguous durable host receipts. An interrupted
  # scene without a receipt stays pending, even after its expected end.
  defp recover(%{pending: nil} = state, _), do: {:ok, state}
  defp recover(%{pending: %{id: id, scenes: scenes} = batch} = state, receipts) do
    start = Map.get(batch, :next_index, 0)
    indices = MapSet.new(Map.get(receipts, id, []))
    count = length(scenes)
    batch = Map.put(batch, :count, count)
    cursor = Enum.reduce_while(start..(count - 1), start, fn i, _ ->
      if MapSet.member?(indices, i), do: {:cont, i + 1}, else: {:halt, i}
    end)
    next = if cursor == count do
      %{state | pending: nil, busy: 0}
    else
      %{state | pending: Map.put(batch, :next_index, cursor)}
    end
    case if(next === state, do: {:ok, state}, else: Store.commit(state, next, nil)) do
      {:ok, saved} -> {:ok, saved}
      {:error, reason} -> {:stop, {:storage_error, reason}}
    end
  end

  # Only the digest map is durable. Rebuild both indexes after replay.
  defp index_tickets(s) do
    base = Map.merge(s, %{by_player: %{}, expirations: :gb_sets.empty()})
    Enum.reduce(s.tickets, base, fn {digest, {player, expiry}}, acc ->
      put_ticket(acc, digest, player, expiry)
    end)
  end

  defp put_ticket(s, digest, player, expiry) do
    %{s | tickets: Map.put(s.tickets, digest, {player, expiry}),
          by_player: Map.put(s.by_player, player, digest),
          expirations: :gb_sets.add({expiry, player}, s.expirations)}
  end

  defp change(s, digest, value) do
    Map.update(s, :ticket_delta, %{digest => value}, &Map.put(&1, digest, value))
  end

  defp revoke(s, player) do
    case Map.pop(s.by_player, player) do
      {nil, _} -> s
      {digest, index} ->
        {{^player, expiry}, tickets} = Map.pop!(s.tickets, digest)
        queue = :gb_sets.delete({expiry, player}, s.expirations)
        change(%{s | by_player: index, tickets: tickets, expirations: queue}, digest, nil)
    end
  end

  defp expire(s, now) do
    if :gb_sets.is_empty(s.expirations) do
      s
    else
      case :gb_sets.smallest(s.expirations) do
        {at, player} when at <= now -> expire(revoke(s, player), now)
        _ -> s
      end
    end
  end

  @impl true
  def handle_call(request, _, state) do
    now = state.clock.()
    current = if state.mode != :entertainment and now >= state.until,
      do: %{state | owner: nil}, else: state
    {reply, result} = dispatch(request, current, now)
    {player, next} = Map.pop(result, :changed_player)
    if next === state do
      {:reply, reply, state}
    else
      case Store.commit(state, next, player) do
        {:ok, saved} -> {:reply, reply, Map.delete(saved, :ticket_delta)}
        {:error, reason} -> {:stop, {:storage_error, reason}, {:error, :storage_failure}, state}
      end
    end
  end

  @impl true
  def terminate(_, state), do: Store.close(state)

  defp dispatch(:pending, s, _), do: {s.pending, s}
  defp dispatch({:ack, id, i}, %{pending: %{id: id} = batch} = s, _) do
    cursor = Map.get(batch, :next_index, 0)
    cond do
      i < cursor -> {:ok, s}
      i > cursor -> {{:error, :out_of_order}, s}
      i + 1 == batch.count -> {:ok, %{s | pending: nil, busy: 0}}
      true -> {:ok, %{s | pending: Map.put(batch, :next_index, i + 1)}}
    end
  end
  defp dispatch({:ack, _, _}, s, _), do: {{:error, :stale_delivery}, s}
  defp dispatch({:resolve, id, _}, %{pending: %{id: id}} = s, _),
    do: {:ok, %{s | pending: nil, busy: 0}}
  defp dispatch({:resolve, _, _}, s, _), do: {{:error, :stale_delivery}, s}

  defp dispatch({:progress, player}, s, _), do: {Map.fetch(s.progress, player), s}

  defp dispatch({:issue, player}, s, now) do
    token = Base.url_encode64(:crypto.strong_rand_bytes(32), padding: false)
    digest = :crypto.hash(:sha256, token)
    expiry = now + @ticket_lifetime
    s = s |> expire(now) |> revoke(player)
    next = put_ticket(s, digest, player, expiry)
    {{:ok, token}, change(next, digest, {player, expiry})}
  end

  defp dispatch({:revoke, player}, s, _), do: {:ok, revoke(s, player)}

  defp dispatch({:tap, digest, event}, s, now) do
    case Map.get(s.tickets, digest) do
      {player, expiry} when expiry > now -> dispatch({:scan, player, :phone, event}, s, now)
      _ -> {{:error, :invalid_ticket}, s}
    end
  end

  defp dispatch({:scan, player, source, event}, s, now) do
    case dispatch({:claim, player, source}, s, now) do
      {{:ok, _}, claimed} ->
        input = event |> Map.delete("source") |> Map.put(:source, source)
        case dispatch({:event, player, input}, claimed, now) do
          {{:ok, _}, _} = success -> success
          {other, _} -> {other, s}
        end
      failure -> failure
    end
  end

  defp dispatch(:status, s, now) do
    mode = if s.mode == :auto, do: (if s.owner, do: :quest, else: :entertainment), else: s.mode
    {%{mode: mode, override: s.mode, claimed: s.owner != nil, busy: now < s.busy or s.pending != nil}, s}
  end

  defp dispatch({:mode, actor, mode}, s, now) do
    if actor == :admin or (is_binary(actor) and actor == s.owner) do
      {:ok, %{s | mode: mode, until: now + @lease}}
    else
      {{:error, :mode_access_denied}, s}
    end
  end

  defp dispatch({:claim, player, source}, s, now) do
    cond do
      s.mode == :entertainment -> {{:error, :paused}, s}
      s.pending != nil -> {{:error, :delivery_pending}, s}
      get_in(s.progress, [player, "quest", "status"]) == "completed" -> {{:error, :completed}, s}
      s.owner != nil and s.owner != player -> {{:error, :occupied}, s}
      true ->
        mod = s.package
        progress = Map.put_new_lazy(s.progress, player, fn ->
          mod.initial_state(%{player: player, source: source, now_ms: now})
        end)
        next = %{s | progress: progress, owner: player, until: now + @lease}
        {{:ok, Map.fetch!(progress, player)}, Map.put(next, :changed_player, player)}
    end
  end

  defp dispatch({:event, player, event}, s, now) do
    cond do
      s.mode == :entertainment -> {{:error, :paused}, s}
      player != s.owner -> {{:error, :not_owner}, s}
      s.pending != nil -> {{:error, :delivery_pending}, s}
      now < s.busy -> {{:error, :show_scene_in_progress}, s}
      true ->
        mod = s.package
        state = Map.fetch!(s.progress, player)
        context = %{package: mod, player: player, interaction: event, now_ms: now}
        case mod.handle_interaction(state, event, context) do
          {:ok, result} -> apply_result(result, state, s, now)
          :ignore -> {:ignore, s}
          {:error, _} = error -> {error, s}
          _ -> {{:error, :invalid_result}, s}
        end
    end
  end

  defp apply_result(result, state, s, now) do
    case normalize_package_result(result, state) do
      {:ok, out} ->
        if Enum.all?(out.scene_intents, &valid_intent?(&1, now, s.delivery)) do
          commit_result(out, s, now)
        else
          {{:error, :invalid_scene_intent}, s}
        end
      {:error, _} = error -> {error, s}
    end
  end

  defp policy(intent), do: result_value(intent, :policy, "exclusive")

  defp valid_intent?(intent, now, delivery) when is_map(intent) do
    duration = integer_value(result_value(intent, :duration_ms, nil))
    start = integer_value(result_value(intent, :start_at_server_ms, 0))
    policy(intent) in ["exclusive", "interactive", "interruptible", "nonblocking"] and
      (delivery != :confirmed or policy(intent) == "exclusive") and
      not (Map.has_key?(intent, :policy) and Map.has_key?(intent, "policy")) and
      is_integer(duration) and duration > 0 and duration <= 600_000 and
      is_integer(start) and start >= 0 and start <= now + 120_000 and start <= 9_223_372_036_854_775_807 - duration and
      not (Map.has_key?(intent, :duration_ms) and Map.has_key?(intent, "duration_ms")) and
      not (Map.has_key?(intent, :start_at_server_ms) and Map.has_key?(intent, "start_at_server_ms"))
  end
  defp valid_intent?(_, _, _), do: false

  defp commit_result(out, s, now) do
    delay = out.scene_intents
      |> Enum.filter(&(policy(&1) == "exclusive"))
      |> Enum.map(&scene_intent_pause_ms(&1, now))
      |> Enum.reject(&is_nil/1) |> Enum.max(fn -> 0 end)
    done = get_in(out.state, ["quest", "status"]) == "completed"
    progress = Map.put(s.progress, s.owner, out.state)
    owner = if done, do: nil, else: s.owner
    # Completion can release ownership on the same tap. Preserve the actual key
    # for the journal, independently of the resulting station owner.
    next = %{s | progress: progress, owner: owner, until: now + @lease, busy: now + delay}
    next = Map.put(next, :changed_player, s.owner)
    if s.delivery == :confirmed and out.scene_intents != [] do
      id = Base.url_encode64(:crypto.strong_rand_bytes(16), padding: false)
      batch = %{id: id, next_index: 0, count: length(out.scene_intents), player: s.owner, created_ms: now, scenes: out.scene_intents}
      {{:ok, Map.put(out, :delivery_id, id)}, %{next | pending: batch}}
    else
      {{:ok, out}, next}
    end
  end

  defp scene_intent_pause_ms(%{} = scene_intent, now_ms) do
    duration_ms =
      integer_value(Map.get(scene_intent, "duration_ms") || Map.get(scene_intent, :duration_ms))

    if is_integer(duration_ms) and duration_ms > 0 do
      start_delay_ms =
        scene_intent
        |> Map.get("start_at_server_ms", Map.get(scene_intent, :start_at_server_ms))
        |> integer_value()
        |> case do
          start_at_ms when is_integer(start_at_ms) -> max(0, start_at_ms - now_ms)
          _start_at_ms -> 0
        end

      start_delay_ms + duration_ms
    end
  end

  defp scene_intent_pause_ms(_scene_intent, _now_ms), do: nil

  defp integer_value(value) when is_integer(value), do: value

  defp integer_value(value) when is_binary(value) do
    case Integer.parse(value) do
      {integer, ""} -> integer
      _invalid -> nil
    end
  end

  defp integer_value(_value), do: nil

  def normalize_package_result(result, fallback_state) when is_map(result) do
    with {:ok, state} <-
           normalize_result_state(result_value(result, :state, fallback_state), fallback_state),
         {:ok, scene_intents} <- normalize_result_list(result_value(result, :scene_intents, [])),
         {:ok, ui_events} <- normalize_result_list(result_value(result, :ui_events, [])),
         {:ok, notifications} <- normalize_result_list(result_value(result, :notifications, [])) do
      {:ok,
       %{
         state: state,
         scene_intents: scene_intents,
         ui_events: ui_events,
         notifications: notifications
       }}
    end
  end

  def normalize_package_result(_result, _fallback_state),
    do: {:error, {:invalid_package_result, :not_a_map}}

  defp normalize_result_state(nil, fallback_state), do: {:ok, fallback_state || %{}}
  defp normalize_result_state(state, _fallback_state) when is_map(state), do: {:ok, state}

  defp normalize_result_state(_state, _fallback_state),
    do: {:error, {:invalid_package_result, {:state, :not_a_map}}}

  defp normalize_result_list(nil), do: {:ok, []}
  defp normalize_result_list(value) when is_list(value), do: {:ok, value}

  defp normalize_result_list(_value),
    do: {:error, {:invalid_package_result, :list_field_not_a_list}}

  defp result_value(result, key, default) when is_atom(key) do
    Map.get(result, key, Map.get(result, Atom.to_string(key), default))
  end
end
