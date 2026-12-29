defmodule CueSprocket.Package do
  @moduledoc "Callbacks for application-owned quests. Keep media in the host application."

  @callback slug() :: String.t()
  @callback name() :: String.t()
  @callback version() :: pos_integer()
  @callback description() :: String.t() | nil
  @callback default_theme_slug() :: String.t() | nil
  @callback initial_state(context :: map()) :: map()
  @callback handle_interaction(state :: map(), interaction :: map(), context :: map()) ::
              {:ok, map()} | :ignore | {:error, term()}
  @callback quest_log(state :: map(), context :: map()) :: map()
  @callback presentation(state :: map(), context :: map()) :: map()
  @callback theme(state :: map(), context :: map()) :: map()
  @callback media_manifest(state :: map(), context :: map()) :: map()
  @callback media_manifest_runtime_paths() :: list([String.t()])
  @callback demo_actions() :: list(map())
  @callback rfid_config(state :: map(), context :: map()) :: map()

  @optional_callbacks media_manifest_runtime_paths: 0, rfid_config: 2, quest_log: 2
end

defmodule CueSprocket.Registry do
  @moduledoc "Build a slug lookup from trusted modules supplied by the application."
  alias CueSprocket.Package

  @spec new([module()]) :: %{optional(String.t()) => module()}
  def new(modules) do
    required = Package.behaviour_info(:callbacks) -- Package.behaviour_info(:optional_callbacks)

    Enum.reduce(modules, %{}, fn mod, acc ->
      Code.ensure_loaded!(mod)

      for {name, arity} <- required, not function_exported?(mod, name, arity) do
        raise ArgumentError, "#{inspect(mod)} lacks #{name}/#{arity}"
      end

      slug = mod.slug()

      unless is_binary(slug) and String.trim(slug) != "" and String.trim(slug) == slug do
        raise ArgumentError, "invalid quest slug"
      end

      if Map.has_key?(acc, slug), do: raise(ArgumentError, "duplicate quest slug: #{slug}")
      Map.put(acc, slug, mod)
    end)
  end
end
