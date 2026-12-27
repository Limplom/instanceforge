import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.time.LocalTime;
import java.time.format.DateTimeFormatter;
import java.util.*;
import java.util.regex.*;

/**
 * Kleiner nachgebauter Minecraft-Server für die schnellen Tests. Er versteht nur, was das Panel braucht:
 * Startmeldungen, server.properties, Spielerlisten, Weltordner und ein paar Konsolenbefehle.
 * Mit --installServer spielt dasselbe Archiv den Installer von Forge und NeoForge.
 *
 * Nach Änderungen neu übersetzen: javac --release 17 -d . Nachbau.java
 */
public class Nachbau {
    static void say(String text) {
        System.out.println("[" + LocalTime.now().format(DateTimeFormatter.ofPattern("HH:mm:ss")) + " INFO]: " + text);
        System.out.flush();
    }

    /** Paper 26 stellt Antworten auf Konsolenbefehle „System chat: “ voran, ältere Versionen nicht. */
    static boolean chat;
    static void reply(String text) { say((chat ? "System chat: " : "") + text); }

    static String resource(String name) throws IOException {
        try (InputStream in = Nachbau.class.getResourceAsStream("/" + name)) {
            return in == null ? "" : new String(in.readAllBytes(), StandardCharsets.UTF_8);
        }
    }

    public static void main(String[] args) throws Exception {
        if (List.of(args).contains("--installServer")) { install(); return; }
        Matcher id = Pattern.compile("\"id\"\\s*:\\s*\"([^\"]+)\"").matcher(resource("version.json"));
        String version = id.find() ? id.group(1) : "unbekannt";
        chat = version.startsWith("26.");
        if (!Files.exists(Path.of("eula.txt")) || !Files.readString(Path.of("eula.txt")).contains("eula=true")) {
            say("You need to agree to the EULA in order to run the server. Go to eula.txt for more info.");
            return;
        }
        say("Starting minecraft server version " + version);
        say("Nachbau: java=" + Runtime.version().feature() + " heap=" + Runtime.getRuntime().maxMemory() / (1 << 20) + "M user=" + System.getProperty("user.name"));
        Properties props = properties(version);
        String level = props.getProperty("level-name");
        for (String suffix : new String[] {"", "_nether", "_the_end"}) {
            Path dir = Path.of(level + suffix);
            Files.createDirectories(dir);
            if (!Files.exists(dir.resolve("level.dat"))) Files.writeString(dir.resolve("level.dat"), "neu");
        }
        Thread.sleep(400);
        say("Done (0.4s)! For help, type \"help\"");
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
        boolean stuck = false;
        for (String line; (line = in.readLine()) != null; ) {
            String[] w = line.strip().replaceFirst("^/", "").split(" ", 3);
            String all = line.strip().replaceFirst("^/", "");
            if (stuck) continue;
            if (all.equals("stop")) {
                say("Stopping the server");
                Thread.sleep(300);
                return;
            } else if (all.equals("klemmen")) { say("Klemmt"); stuck = true; }
            else if (all.equals("absturz")) { say("Absturz"); System.exit(3); }
            else if (all.equals("save-off")) reply("Automatic saving is now disabled");
            else if (all.equals("save-on")) reply("Automatic saving is now enabled");
            else if (all.startsWith("save-all")) { Thread.sleep(200); reply("Saved the game"); }
            else if (w[0].equals("say")) say("[Server] " + all.substring(4));
            else if (w[0].equals("whitelist") && w.length == 2) {
                props.setProperty("white-list", String.valueOf(w[1].equals("on")));
                store(props);
                reply("Whitelist is now turned " + w[1]);
            } else if (w[0].equals("whitelist")) change("whitelist.json", w[2], w[1].equals("add"), null);
            else if (w[0].equals("ban")) change("banned-players.json", w[1], true, w.length > 2 ? w[2] : "Banned by an operator.");
            else if (w[0].equals("pardon")) change("banned-players.json", w[1], false, null);
            else say("Unknown or incomplete command, see below for error");
        }
    }

    /** Wie Minecraft: fehlende Werte ergänzen, unbekannte behalten, Datei komplett neu schreiben. */
    static Properties properties(String version) throws IOException {
        Properties p = new Properties();
        Path file = Path.of("server.properties");
        if (Files.exists(file)) try (Reader r = Files.newBufferedReader(file, StandardCharsets.UTF_8)) { p.load(r); }
        String defaults = "level-name=world server-port=25565 max-players=20 motd=A_Minecraft_Server gamemode=survival difficulty=easy view-distance=10 "
            + "simulation-distance=10 spawn-protection=16 player-idle-timeout=0 level-seed= white-list=false enforce-whitelist=false allow-flight=false "
            + "hardcore=false force-gamemode=false online-mode=true enable-rcon=false rcon.password=";
        int[] v = Arrays.stream((version + ".0.0").split("\\.")).limit(3).mapToInt(x -> x.matches("\\d+") ? Integer.parseInt(x) : 0).toArray();
        // Seit 1.21.9 sind das Spielregeln und keine Einträge mehr
        if (v[0] == 1 && (v[1] < 21 || v[1] == 21 && v[2] < 9)) defaults += " pvp=true allow-nether=true spawn-monsters=true enable-command-block=false";
        for (String d : defaults.split(" ")) {
            String[] kv = d.split("=", 2);
            p.putIfAbsent(kv[0], kv[1].replace('_', ' '));
        }
        store(p);
        return p;
    }

    static void store(Properties p) throws IOException {
        try (OutputStream out = Files.newOutputStream(Path.of("server.properties"))) { p.store(out, "Minecraft server properties"); }
    }

    static void change(String file, String name, boolean add, String reason) throws IOException {
        // Namen mit zz gibt es bei diesem Nachbau nicht
        if (name.startsWith("zz")) { reply("That player does not exist"); return; }
        List<String> rows = new ArrayList<>();
        if (Files.exists(Path.of(file))) {
            Matcher m = Pattern.compile("\\{[^{}]*\\}").matcher(Files.readString(Path.of(file)));
            while (m.find()) if (!m.group().toLowerCase().matches("(?s).*\"name\"\\s*:\\s*\"" + name.toLowerCase() + "\".*")) rows.add(m.group());
        }
        if (add) rows.add("{\"uuid\": \"" + UUID.nameUUIDFromBytes(name.getBytes()) + "\", \"name\": \"" + name + "\""
            + (reason == null ? "" : ", \"created\": \"2026-01-01 00:00:00 +0000\", \"source\": \"Server\", \"expires\": \"forever\", \"reason\": \"" + reason.replace("\\", "\\\\").replace("\"", "\\\"") + "\"") + "}");
        Files.writeString(Path.of(file), "[" + String.join(",\n", rows) + "]");
        reply((add ? "Added " : "Removed ") + name + ": " + file);
    }

    /** installer.txt im Archiv nennt die Datei mit den Startargumenten, die der echte Installer anlegen würde. */
    static void install() throws Exception {
        String target = resource("installer.txt").strip();
        if (target.isEmpty()) { System.out.println("Installer kaputt"); System.exit(1); }
        Path args = Path.of(target);
        Files.createDirectories(args.getParent());
        Files.copy(Path.of(Nachbau.class.getProtectionDomain().getCodeSource().getLocation().toURI()), Path.of("libraries/nachbau.jar"), StandardCopyOption.REPLACE_EXISTING);
        Files.writeString(args, "-cp libraries/nachbau.jar Nachbau\n");
        Files.writeString(Path.of("run.sh"), "#!/bin/sh\n");
        System.out.println("The server installed successfully");
    }
}
