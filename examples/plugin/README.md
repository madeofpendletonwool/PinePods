# Example plugin

A pretend speaker that shows what a Pinepods plugin can do: settings of every type, a status, actions,
and a device with every kind of control. It makes no sound; it plays by counting the seconds.

1. Have an admin turn on **Settings > Server > Plugin access > Allow plugins**.
2. Create a plugin in **Settings > Plugins**, tick everything and copy its token.
3. Start it:

   ```sh
   PINEPODS_TOKEN=ppl_... docker compose up --build
   ```

   or without Docker:

   ```sh
   pip install "websockets>=14,<16"
   PINEPODS_URL=http://localhost:8040 PINEPODS_TOKEN=ppl_... python plugin.py
   ```

Set the address in `compose.yml` to one the container can reach. "Test connection" fails until you enter
a password on the plugin's page; any text will do. Raise **Pace** there to get to the end of an episode sooner.
