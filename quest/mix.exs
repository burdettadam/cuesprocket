defmodule CueSprocket.MixProject do
  use Mix.Project

  def application, do: [extra_applications: [:crypto]]

  def project do
    [app: :cuesprocket, version: "0.1.0-rc.2", elixir: "~> 1.14", deps: [],
     package: [licenses: ["Apache-2.0"]]]
  end
end
