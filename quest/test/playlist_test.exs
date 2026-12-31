defmodule CueSprocket.PlaylistTest do
  use ExUnit.Case, async: true
  alias CueSprocket.Playlist

  test "each cycle is complete and the boundary does not repeat" do
    {draws, _} = Enum.map_reduce(1..300, {nil, []}, fn _, state ->
      Playlist.draw([1, 2, 3], state, &Function.identity/1)
    end)
    for cycle <- Enum.chunk_every(draws, 3), do: assert(Enum.sort(cycle) == [1, 2, 3])
    for [a, b] <- Enum.chunk_every(draws, 2, 1, :discard), do: assert(a != b)
    assert {1, {1, []}} = Playlist.draw([1], {1, [2]}, &Function.identity/1)
    assert_raise ArgumentError, fn -> Playlist.draw([1, 1], {nil, []}, &Function.identity/1) end
  end

  test "preserves audio and stable order and extends the timeline" do
    audio = %{"type" => "audio", "at_ms" => 0}
    led = %{"type" => "led", "at_ms" => 0}
    scene = %{"commands" => [led, audio], "duration_ms" => 500}
    assert Playlist.compensate(scene, 0) == scene
    assert %{"commands" => [^audio, %{"at_ms" => 80}], "duration_ms" => 580} =
             Playlist.compensate(scene, 80)
  end
end
