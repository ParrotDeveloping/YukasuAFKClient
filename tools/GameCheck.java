// Records what the game itself does, so that examples/game_check.rs can compare our code with it:
// physics.txt holds a player's movement through random scenes, items.txt every kind of item stack
// in network form.
//
//   java --add-opens java.base/java.lang=ALL-UNNAMED -cp <game classpath> tools/GameCheck.java <scenes>
//
// Run it in an empty folder that holds an eula.txt and a server.properties with a flat world.

import com.mojang.authlib.GameProfile;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.PrintWriter;
import java.util.ArrayList;
import java.util.List;
import java.util.Random;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicReference;
import net.minecraft.core.BlockPos;
import net.minecraft.core.component.DataComponentPatch;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.item.CreativeModeTabs;
import net.minecraft.world.item.Item;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.phys.Vec3;

public class GameCheck {
    /** A player whose movement is computed here instead of being reported by a client. */
    static class Puppet extends ServerPlayer {
        float side, ahead;
        boolean jump;

        Puppet(MinecraftServer server, ServerLevel level) {
            super(server, level, new GameProfile(new UUID(1, 1), "Puppet"), ClientInformation.createDefault());
            getAbilities().invulnerable = true;
        }

        @Override public boolean isClientAuthoritative() { return false; }

        // Cactus and lava must not add knockback of their own.
        @Override public boolean hurtServer(ServerLevel level, net.minecraft.world.damagesource.DamageSource source, float damage) { return false; }

        // Touching water unlocks recipes, which needs a real connection.
        @Override public int awardRecipes(java.util.Collection<net.minecraft.world.item.crafting.RecipeHolder<?>> recipes) { return 0; }

        @Override protected void applyInput() {
            // What LocalPlayer.modifyInput does to the keys.
            var x = side * 0.98f;
            var z = ahead * 0.98f;
            if (side != 0 && ahead != 0) {
                x = side * (float) Math.sqrt(0.5);
                z = ahead * (float) Math.sqrt(0.5);
            }
            xxa = x;
            zza = z;
            jumping = jump;
        }

        void step() {
            setOldPosAndRot();
            baseTick();
            aiStep();
        }
    }

    static MinecraftServer server() throws Exception {
        while (true) {
            for (var thread : Thread.getAllStackTraces().keySet()) {
                if (!thread.getName().equals("Server thread")) continue;
                var holder = Thread.class.getDeclaredField("holder");
                holder.setAccessible(true);
                var task = holder.get(thread).getClass().getDeclaredField("task");
                task.setAccessible(true);
                var run = task.get(holder.get(thread));
                for (var field : run.getClass().getDeclaredFields()) {
                    field.setAccessible(true);
                    if (field.get(run) instanceof AtomicReference<?> r && r.get() instanceof MinecraftServer s && s.isReady()) return s;
                }
            }
            Thread.sleep(200);
        }
    }

    static List<BlockState> palette() {
        var blocks = new Block[] {Blocks.STONE, Blocks.STONE, Blocks.OAK_PLANKS, Blocks.STONE_SLAB, Blocks.OAK_STAIRS, Blocks.OAK_FENCE,
            Blocks.COBBLESTONE_WALL, Blocks.OAK_TRAPDOOR, Blocks.SNOW, Blocks.ICE, Blocks.BLUE_ICE, Blocks.SLIME_BLOCK, Blocks.SOUL_SAND,
            Blocks.HONEY_BLOCK, Blocks.WATER, Blocks.WATER, Blocks.LAVA, Blocks.COBWEB, Blocks.LADDER, Blocks.VINE, Blocks.CACTUS, Blocks.HAY_BLOCK,
            Blocks.DIRT_PATH, Blocks.CHEST, Blocks.ANVIL, Blocks.CAKE, Blocks.OAK_FENCE_GATE, Blocks.IRON_BARS, Blocks.SWEET_BERRY_BUSH, Blocks.HOPPER};
        var states = new ArrayList<BlockState>();
        for (var block : blocks) for (var i = 0; i < 6; i++) {
            var all = block.getStateDefinition().getPossibleStates();
            states.add(all.get(Math.floorMod(i * 7919 + 13, all.size())));
        }
        return states;
    }

    static void record(ServerLevel level, MinecraftServer server, PrintWriter out, Random random, List<BlockState> palette) {
        final int size = 5, y0 = 100;
        var origin = new BlockPos(8, y0, 8);
        var flags = Block.UPDATE_KNOWN_SHAPE | Block.UPDATE_SKIP_ON_PLACE;
        for (var p : BlockPos.betweenClosed(origin.offset(-size - 3, -3, -size - 3), origin.offset(size + 3, 8, size + 3))) {
            level.setBlock(p, Blocks.AIR.defaultBlockState(), flags);
        }
        var density = random.nextInt(4) * 6;
        var line = new StringBuilder("[");
        for (var p : BlockPos.betweenClosed(origin.offset(-size, -2, -size), origin.offset(size, 3, size))) {
            var floor = p.getY() < y0;
            var edge = Math.abs(p.getX() - 8) == size || Math.abs(p.getZ() - 8) == size;
            var rare = random.nextInt(100) < (floor ? 25 : density);
            var state = rare ? palette.get(random.nextInt(palette.size())) : floor || edge && p.getY() < y0 + 2 ? Blocks.STONE.defaultBlockState() : null;
            if (state == null) continue;
            level.setBlock(p, state, flags);
            state = level.getBlockState(p);
            if (line.length() > 1) line.append(',');
            line.append("[%d,%d,%d,%d]".formatted(p.getX(), p.getY(), p.getZ(), Block.getId(state)));
        }
        var player = new Puppet(server, level);
        player.setPos(8.5 + random.nextInt(5) - 2, y0 + random.nextInt(5), 8.5 + random.nextInt(5) - 2);
        while (!level.noCollision(player)) player.setPos(player.position().add(0, 0.5, 0));
        player.setYRot(random.nextInt(72) * 5 - 180);
        var start = player.position();
        line.append("],\"yaw\":" + player.getYRot() + ",\"start\":[" + start.x + "," + start.y + "," + start.z + "],\"ticks\":[");
        for (var tick = 0; tick < 80; tick++) {
            if (tick % 10 == 0) {
                player.ahead = random.nextInt(3) - 1;
                player.side = random.nextInt(3) - 1;
                player.jump = random.nextInt(4) == 0;
            }
            var push = "null";
            if (random.nextInt(25) == 0) {
                var v = new Vec3((random.nextInt(9) - 4) / 8.0, random.nextInt(5) / 8.0, (random.nextInt(9) - 4) / 8.0);
                player.setDeltaMovement(v);
                push = "[" + v.x + "," + v.y + "," + v.z + "]";
            }
            player.step();
            var p = player.position();
            if (tick > 0) line.append(',');
            var v = player.getDeltaMovement();
            line.append("[%d,%d,%b,%s,%s,%s,%s,%b,%s,%s,%s]".formatted((int) player.ahead, (int) player.side, player.jump, push,
                p.x, p.y, p.z, player.onGround(), v.x, v.y, v.z));
        }
        out.println("{\"blocks\":" + line + "]}");
    }

    static void item(PrintWriter out, MinecraftServer server, Item item, int count, DataComponentPatch patch) {
        var buf = new RegistryFriendlyByteBuf(Unpooled.buffer(), server.registryAccess());
        try {
            buf.writeVarInt(count);
            buf.writeVarInt(BuiltInRegistries.ITEM.getId(item));
            DataComponentPatch.STREAM_CODEC.encode(buf, patch);
            out.println(BuiltInRegistries.ITEM.getKey(item).getPath() + " " + ByteBufUtil.hexDump(buf));
        } catch (Exception e) {
            System.err.println("skipped " + item + ": " + e);
        }
    }

    /** Every item with all its usual components spelled out, then everything in the creative inventory. */
    static void items(PrintWriter out, MinecraftServer server) {
        for (var item : BuiltInRegistries.ITEM) {
            var patch = DataComponentPatch.builder();
            for (var component : item.components()) patch.set(component);
            item(out, server, item, 1, patch.build());
        }
        CreativeModeTabs.tryRebuildTabContents(server.overworld().enabledFeatures(), true, server.registryAccess());
        for (var stack : CreativeModeTabs.searchTab().getDisplayItems()) {
            item(out, server, stack.getItem(), stack.getCount(), stack.getComponentsPatch());
        }
    }

    public static void main(String[] args) throws Exception {
        new Thread(() -> {
            try {
                net.minecraft.server.Main.main(new String[] {"nogui"});
            } catch (Exception e) {
                throw new RuntimeException(e);
            }
        }).start();
        var server = server();
        try (var out = new PrintWriter("physics.txt"); var items = new PrintWriter("items.txt")) {
            server.submit(() -> {
                items(items, server);
                var level = server.overworld();
                for (var i = 0; i < 9; i++) level.getChunk(i % 3 - 1, i / 3 - 1);
                var random = new Random(1);
                var palette = palette();
                for (var i = 0; i < Integer.parseInt(args[0]); i++) record(level, server, out, random, palette);
            }).join();
        } catch (Throwable e) {
            e.printStackTrace();
        }
        // The server thread would keep the program alive.
        Runtime.getRuntime().halt(0);
    }
}
