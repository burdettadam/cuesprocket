# Run with Elixir 1.15+ and Hex. This station is local and uses synthetic inputs only.
Mix.install([
  {:cuesprocket, path: Path.expand("../quest", __DIR__)},
  {:phoenix, "~> 1.7.14"}, {:bandit, "~> 1.5"}, {:jason, "~> 1.4"}
])

defmodule Renderer do
  use GenServer

  def start_link, do: GenServer.start_link(__MODULE__, nil, name: __MODULE__)
  def evaluate(args), do: GenServer.call(__MODULE__, args, 10_000)

  def init(nil) do
    Process.flag(:trap_exit, true)
    {:ok, nil}
  end

  def handle_call(args, _, current) do
    # Allow the initial serial reset before accepting station input.
    timeout = if is_nil(current), do: 8_000, else: 2_000
    port = current || Port.open({:spawn_executable, System.find_executable("python3")}, [
      :binary, :exit_status, {:line, 4096}, {:args, ["-B", Path.join(__DIR__, "beacon.py")]}
    ])
    try do
      Port.command(port, [Jason.encode!(args), 10])
      receive do
        {^port, {:data, {:eol, json}}} -> {:reply, {:ok, json}, port}
        {^port, _} -> reset(port)
        {:EXIT, ^port, _} -> reset(port)
      after
        timeout -> reset(port)
      end
    rescue
      ArgumentError -> reset(port)
    end
  end

  defp reset(port) do
    if Port.info(port), do: Port.close(port)
    {:reply, :error, nil}
  end

  def handle_info({:EXIT, port, _}, port), do: {:noreply, nil}
  def handle_info(_, port), do: {:noreply, port}
end

defmodule Beacon do
  @behaviour CueSprocket.Package
  def slug, do: "beacon"
  def version, do: 1
  def name, do: "Harbor beacon"
  def description, do: "Restore the light in three taps."
  def default_theme_slug, do: nil
  def theme(_, _), do: %{}
  def media_manifest(_, _), do: %{}
  def demo_actions, do: [%{type: :tap}]
  def initial_state(_), do: %{level: 0}
  def presentation(s, _), do: s
  def handle_interaction(%{level: n} = state, event, _) do
    active = prompt(state)
    case event do
      %{type: :arm} when is_nil(active) ->
        run = "r" <> Base.encode16(:crypto.strong_rand_bytes(12))
        with {:ok, cue} <- render(run, 0, :start) do
          window = %{run: run, epoch: epoch(), start: now(), duration: cue["duration_ms"]}
          # The package validates the run and window while this prompt is active.
          {:ok, %{state: Map.put(state, :window, window), scene_intents: [Map.put(cue, "policy", "interactive")]}}
        end
      %{type: :choice, run: run, source: source} when source in [:rfid, :phone] ->
        case active do
          %{run: ^run, elapsed: elapsed} ->
            with {:ok, cue} <- render(run, elapsed, source) do
              case cue["status"] do
                "accepted" -> advance(n, cue)
                "early" -> {:error, :early}
                _ -> {:error, :stale}
              end
            end
          _ -> {:error, :stale}
        end
      %{type: :tap} when is_nil(active) -> advance(n, %{"duration_ms" => 500})
      %{type: type} when type in [:tap, :arm] -> {:error, :waiting}
      _ -> :ignore
    end
  end

  defp advance(n, cue) do
    next = rem(n + 1, 4)
    {:ok, %{state: %{level: next}, scene_intents: [Map.put(cue, "level", next)]}}
  end

  defp now, do: System.monotonic_time(:millisecond)
  defp epoch, do: :persistent_term.get({Beacon, :epoch})
  def prompt(%{window: w}) do
    elapsed = now() - w.start
    if w.epoch == epoch() and elapsed >= 0 and elapsed < w.duration,
      do: %{run: w.run, elapsed: elapsed, remaining: w.duration - elapsed}
  end
  def prompt(_), do: nil

  defp render(run, elapsed, source) do
    with {:ok, json} <- Renderer.evaluate([run, elapsed, Atom.to_string(source)]),
         {:ok, %{"run" => ^run, "duration_ms" => ms} = cue} when is_integer(ms) <- Jason.decode(json) do
      {:ok, cue}
    else
      _ -> {:error, :renderer_unavailable}
    end
  rescue
    ErlangError -> {:error, :renderer_unavailable}
  end
end

defmodule StationPage do
  import Plug.Conn
  alias CueSprocket.Session
  def init(action), do: action
  def call(conn, :index) do
    # This loopback-only demo models one registered browser. No player IDs in URLs.
    {:ok, ticket} = Session.issue_ticket(DemoStation, "first")
    conn
    |> put_resp_cookie("cue_demo", ticket, http_only: true, same_site: "Strict", max_age: 43_200)
    |> put_resp_header("cache-control", "no-store")
    |> put_resp_content_type("text/html") |> send_file(200, Path.join(__DIR__, "index.html"))
  end
  def call(conn, :action) do
    if get_req_header(conn, "x-cuesprocket") == ["demo"] do
      # One mailbox orders admission, pause, and output dispatch together.
      body = Agent.get_and_update(StationOrder, fn previous ->
        generation = previous + 1
        {execute(conn, generation), generation}
      end, 30_000)
      conn |> put_resp_content_type("application/json") |> send_resp(200, Jason.encode!(body))
    else
      send_resp(conn, 403, "Local demo only")
    end
  end

  defp execute(conn, generation) do
    event = case get_req_header(conn, "x-cue-run") do
      [] -> %{type: :tap}
      [run] -> %{type: :choice, run: run}
      _ -> %{type: :choice, run: nil}
    end
    result = case conn.path_params["cmd"] do
      "phone" ->
        token = fetch_cookies(conn).req_cookies["cue_demo"]
        render_tap(Session.tap_phone(DemoStation, token, event), "first")
      "arm" -> render_tap(Session.tap_tag(DemoStation, "first", %{type: :arm}), "first")
      cmd when cmd in ["guest", "rfid"] ->
        player = if cmd == "guest", do: "second", else: "first"
        render_tap(Session.tap_tag(DemoStation, player, event), player)
      cmd -> action(cmd)
    end
    status = Session.status(DemoStation)
    window = case Session.progress(DemoStation, "first") do
      {:ok, state} -> Beacon.prompt(state)
      :error -> nil
    end
    body = Map.merge(status, result) |> Map.put(:window, window)
    if System.get_env("CUE_BUILD") do
      cue = if conn.path_params["cmd"] == "pause", do: %{}, else: List.first(Map.get(result, :scenes, []))
      cue = if cue, do: Map.put(cue, "generation", generation)
      case Renderer.evaluate(["outputs", cue]) do
        {:ok, json} -> Map.put(body, :outputs, Jason.decode!(json))
        _ -> Map.put(body, :outputs, %{state: :failed})
      end
    else
      body
    end
  end

  defp action("pause"), do: change(:entertainment)
  defp action("resume"), do: change(:quest)
  defp action("status") do
    case Session.progress(DemoStation, "first") do
      {:ok, state} -> %{level: state.level}
      :error -> %{}
    end
  end
  defp action(_), do: %{error: :unknown_command}

  defp render_tap({:ok, out}, player), do: %{level: out.state.level, player: player, scenes: out.scene_intents}
  defp render_tap({:error, reason}, _), do: %{error: reason}
  defp render_tap(:ignore, _), do: %{error: :ignored}
  defp change(mode) do
    :ok = Session.mode(DemoStation, :admin, mode)
    %{}
  end
end

defmodule StationRouter do
  use Phoenix.Router
  get "/", StationPage, :index
  post "/action/:cmd", StationPage, :action
end

{:ok, _} = Renderer.start_link()
if System.get_env("CUE_BUILD") do
  {:ok, ready} = Renderer.evaluate(["outputs", nil])
  %{"state" => "ready"} = Jason.decode!(ready)
end
:persistent_term.put({Beacon, :epoch}, :crypto.strong_rand_bytes(16))
db = unless "--check" in System.argv(), do: System.get_env("CUESPROCKET_DB")
{:ok, _} = CueSprocket.Session.start_link(package: Beacon, name: DemoStation, store_path: db)
{:ok, _} = Agent.start_link(fn -> 0 end, name: StationOrder)
if "--check" in System.argv() do
  page = StationRouter.call(Plug.Test.conn(:get, "/"), StationRouter.init([]))
  %{value: token, http_only: true} = page.resp_cookies["cue_demo"]
  post = fn cmd ->
    Plug.Test.conn(:post, "/action/" <> cmd)
    |> Plug.Test.put_req_cookie("cue_demo", token)
    |> Plug.Conn.put_req_header("x-cuesprocket", "demo")
    |> StationRouter.call(StationRouter.init([]))
    |> Map.fetch!(:resp_body)
    |> Jason.decode!()
  end
  %{"level" => 1} = post.("rfid")
  %{"error" => "occupied"} = post.("guest")
  %{"mode" => "entertainment"} = post.("pause")
  %{"error" => "paused"} = post.("phone")
  %{"mode" => "quest"} = post.("resume")
  Process.sleep(550)
  %{"level" => 2} = post.("phone")
  choose = fn cmd, run ->
    Plug.Test.conn(:post, "/action/" <> cmd)
    |> Plug.Test.put_req_cookie("cue_demo", token)
    |> Plug.Conn.put_req_header("x-cuesprocket", "demo")
    |> Plug.Conn.put_req_header("x-cue-run", run)
    |> StationRouter.call(StationRouter.init([]))
    |> Map.fetch!(:resp_body)
    |> Jason.decode!()
  end
  Process.sleep(550)
  %{"window" => %{"run" => first}, "level" => 2, "busy" => false,
    "scenes" => [%{"policy" => "interactive"}]} = post.("arm")
  %{"error" => "occupied"} = choose.("guest", first)
  %{"error" => "waiting"} = post.("rfid")
  Process.sleep(260)
  %{"level" => 3, "scenes" => [%{"node" => "phone", "strip" => [18, 96, 60], "power" => 48}], "window" => nil} = choose.("phone", first)
  %{"error" => "show_scene_in_progress"} = choose.("phone", first)
  Process.sleep(850)
  %{"window" => %{"run" => second}} = post.("arm")
  %{"error" => "stale"} = choose.("rfid", first)
  Process.sleep(260)
  %{"level" => 0, "scenes" => [%{"node" => "tag", "strip" => [96, 52, 12], "power" => 32}]} = choose.("rfid", second)
  if System.get_env("CUE_BUILD") do
    Process.sleep(1100)
    %{"outputs" => %{"state" => "stopped", "strip" => %{"sent" => n}, "power" => %{"sent" => m}}} = post.("status")
    true = n > 0 and m > 0
  end
  # Parallel pauses and taps may arrive in either order. A completed pause
  # must leave outputs stopped, even after all in-flight requests return.
  tasks = for cmd <- ["rfid", "pause", "phone"], do: Task.async(fn -> post.(cmd) end)
  Enum.each(tasks, &Task.await(&1, 10_000))
  %{"mode" => "entertainment"} = status = post.("status")
  if System.get_env("CUE_BUILD") do
    %{"outputs" => %{"state" => "stopped"}} = status
  end
  IO.puts("Station route checks passed")
else
  {:ok, _} = Bandit.start_link(plug: StationRouter, ip: {127, 0, 0, 1}, port: 4080)
  IO.puts("Open http://127.0.0.1:4080")
  Process.sleep(:infinity)
end
