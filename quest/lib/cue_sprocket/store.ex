defmodule CueSprocket.Store do
  @moduledoc """
  One trusted DETS file per station. A checkpoint and a bounded set of changes
  share the same file. Each transition replaces one record and syncs before reply.
  """
  @fields [:mode, :owner, :until, :busy, :tickets]
  @limit 32
  defp fields(%{delivery: :confirmed}), do: [:pending | @fields]
  defp fields(_), do: @fields

  def open(nil, state), do: {:ok, Map.put(state, :store, nil)}

  def open(path, state) when is_binary(path) do
    path = Path.expand(path)
    key = {__MODULE__, node(), path}

    case :global.register_name(key, self()) do
      :no ->
        {:error, :station_already_open}

      :yes ->
        result =
          with :ok <- File.mkdir_p(Path.dirname(path)),
               {:ok, table} <- :dets.open_file(key, file: String.to_charlist(path), type: :set) do
            format = {3, state.delivery, state.package.slug(), state.package.version()}
            base = Map.put(state, :store, %{table: table, format: format, epoch: 0, slot: 0})

            case restore(base) do
              {:ok, _} = ok ->
                ok

              error ->
                :dets.close(table)
                error
            end
          end

        if match?({:error, _}, result), do: :global.unregister_name(key)
        result
    end
  end

  defp restore(%{store: %{table: t, format: format}} = base) do
    case :dets.lookup(t, :station) do
      [] ->
        if :dets.info(t, :size) == 0, do: {:ok, base}, else: {:error, :missing_checkpoint}

      [{:station, ^format, epoch, snapshot}]
      when is_integer(epoch) and epoch > 0 and is_map(snapshot) ->
        keys = [:progress | fields(base)]

        if Enum.all?(keys, &Map.has_key?(snapshot, &1)) and is_map(snapshot.progress) do
          state = Map.merge(base, Map.take(snapshot, keys))
          replay(put_in(state.store.epoch, epoch))
        else
          {:error, :incomplete_snapshot}
        end

      _ ->
        {:error, :incompatible_station}
    end
  end

  # A new checkpoint changes generation in a single write. Older slots are
  # ignored and reused in order. Never replay past a missing change.
  defp replay(%{store: %{table: t, epoch: epoch}} = base) do
    Enum.reduce_while(1..@limit, {:ok, base}, fn i, {:ok, current} = acc ->
      key = {:change, i}

      case :dets.lookup(t, key) do
        [] ->
          {:cont, acc}

        [{^key, old, _, _}] when is_integer(old) and old < epoch ->
          {:cont, acc}

        [{^key, ^epoch, attrs, players}]
        when i == current.store.slot + 1 and is_map(attrs) and is_map(players) ->
          next = Map.merge(current, Map.take(attrs, fields(current)))
          tickets = Enum.reduce(Map.get(attrs, :ticket_delta, %{}), next.tickets, fn
            {digest, nil}, acc -> Map.delete(acc, digest)
            {digest, value}, acc -> Map.put(acc, digest, value)
          end)
          next = %{next | tickets: tickets, progress: Map.merge(current.progress, players)}
          case attrs do
            %{cursor: {id, from, to}} ->
              case next.pending do
                %{id: ^id, next_index: ^from, count: n} when is_integer(to) and to > from and to < n ->
                  next = put_in(next.pending.next_index, to)
                  {:cont, {:ok, put_in(next.store.slot, i)}}
                _ -> {:halt, {:error, :invalid_cursor}}
              end
            %{cursor: _} -> {:halt, {:error, :invalid_cursor}}
            _ -> {:cont, {:ok, put_in(next.store.slot, i)}}
          end

        _ ->
          {:halt, {:error, :incomplete_journal}}
      end
    end)
  end

  def commit(_, %{store: nil} = state, _), do: {:ok, state}

  def commit(old, %{store: store} = state, player) do
    {record, updated} =
      if store.epoch == 0 or store.slot == @limit do
        epoch = store.epoch + 1
        snapshot = Map.take(state, [:progress | fields(state)])
        {{:station, store.format, epoch, snapshot}, %{store | epoch: epoch, slot: 0}}
      else
        # Batch IDs identify immutable scene lists. Journal only the advance.
        {keys, delta} = case {old.pending, state.pending} do
          {%{id: id, next_index: from}, %{id: id, next_index: to}} when from != to ->
            {@fields, %{cursor: {id, from, to}}}
          _ -> {fields(state), %{}}
        end
        delta = Map.merge(delta, Map.take(state, [:ticket_delta]))
        attrs = for k <- keys, k != :tickets, old[k] !== state[k], into: delta, do: {k, state[k]}
        players =
          if is_nil(player) or
               Map.fetch(old.progress, player) === Map.fetch(state.progress, player) do
            %{}
          else
            Map.take(state.progress, [player])
          end

        slot = store.slot + 1
        {{{:change, slot}, store.epoch, attrs, players}, %{store | slot: slot}}
      end

    with :ok <- :dets.insert(store.table, record), :ok <- :dets.sync(store.table) do
      {:ok, %{state | store: updated}}
    end
  end

  def close(%{store: nil}), do: :ok

  def close(%{store: %{table: table}}) do
    :dets.close(table)
    :global.unregister_name(table)
  end
end
