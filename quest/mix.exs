defmodule CueSprocket.MixProject do
  use Mix.Project

  def application, do: [extra_applications: [:crypto]]

  def project do
    [app: :cuesprocket, version: "0.2.0-rc.5", elixir: "~> 1.14", deps: [],
     package: [licenses: ["Apache-2.0"]]]
  end
end
