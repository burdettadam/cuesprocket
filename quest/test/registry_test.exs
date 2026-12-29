defmodule CueSprocket.RegistryTest do
  use ExUnit.Case, async: true
  alias CueSprocket.Registry

  defmodule Switch do
    @behaviour CueSprocket.Package
    def slug, do: "switch"
    def name, do: "Switch"
    def version, do: 1
    def description, do: nil
    def default_theme_slug, do: nil
    def initial_state(_), do: %{on: false}
    def handle_interaction(state, %{type: :tap}, _), do: {:ok, %{state: %{state | on: !state.on}}}
    def handle_interaction(_, _, _), do: :ignore
    def presentation(state, _), do: state
    def theme(_, _), do: %{}
    def media_manifest(_, _), do: %{}
    def demo_actions, do: [%{type: :tap}]
  end

  test "the host controls which quests are present" do
    assert Registry.new([]) == %{}
    mod = Map.fetch!(Registry.new([Switch]), "switch")
    state = mod.initial_state(%{})
    assert {:ok, %{state: %{on: true}}} = mod.handle_interaction(state, %{type: :tap}, %{})
    assert :ignore = mod.handle_interaction(state, %{}, %{})
  end

  test "invalid packages and duplicate slugs fail at registration" do
    assert_raise ArgumentError, ~r/lacks/, fn -> Registry.new([String]) end
    assert_raise ArgumentError, ~r/duplicate/, fn -> Registry.new([Switch, Switch]) end
  end
end
