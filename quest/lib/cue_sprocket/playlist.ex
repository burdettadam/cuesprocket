defmodule CueSprocket.Playlist do
  @moduledoc "Selection with caller-owned state and output latency compensation."

  def choose([first | _] = items, previous, key) when is_function(key, 1) do
    case Enum.reject(items, &(key.(&1) == previous)) do
      [] -> first
      candidates -> Enum.random(candidates)
    end
  end

  def draw([_ | _] = items, {previous, remaining}, key) when is_function(key, 1) do
    # Store keys so a revised list cannot replay stale payloads.
    by_id = Map.new(items, &{key.(&1), &1})
    if map_size(by_id) != length(items), do: raise(ArgumentError, "duplicate playlist key")

    [id | rest] =
      case Enum.filter(remaining, &Map.has_key?(by_id, &1)) do
        [] ->
          id = key.(choose(items, previous, key))
          [id | Enum.shuffle(List.delete(Map.keys(by_id), id))]

        queue ->
          queue
      end

    {Map.fetch!(by_id, id), {id, rest}}
  end

  def compensate(scene, 0), do: scene

  def compensate(%{"commands" => commands, "duration_ms" => duration} = scene, ms)
      when ms in 1..1500 do
    shifted =
      commands
      |> Enum.map(fn
        %{"type" => "audio"} = command -> command
        command -> Map.update!(command, "at_ms", &(&1 + ms))
      end)
      |> Enum.sort_by(& &1["at_ms"])

    %{scene | "commands" => shifted, "duration_ms" => duration + ms}
  end
end
