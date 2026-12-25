// Writes how hard every block state of an installed game is to break, for tools/gen_mining.js:
//   java -cp <game classpath> tools/GameMining.java <output.json>
// "states" holds one [name, hardness, needs the right tool, number of states] per run of equal states.

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.StringJoiner;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.Block;

public class GameMining {
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var attributes = new StringJoiner(",", "{", "}");
        for (var attribute : BuiltInRegistries.ATTRIBUTE) {
            attributes.add("\"%s\":%d".formatted(BuiltInRegistries.ATTRIBUTE.getKey(attribute).getPath(),
                BuiltInRegistries.ATTRIBUTE.getId(attribute)));
        }
        var out = new StringJoiner(",\n", "[", "]");
        String last = null;
        var count = 0;
        for (var state : Block.BLOCK_STATE_REGISTRY) {
            var row = "[\"%s\",%s,%s".formatted(BuiltInRegistries.BLOCK.getKey(state.getBlock()).getPath(),
                state.getDestroySpeed(EmptyBlockGetter.INSTANCE, BlockPos.ZERO), state.requiresCorrectToolForDrops());
            if (last != null && !row.equals(last)) {
                out.add(last + "," + count + "]");
                count = 0;
            }
            last = row;
            count++;
        }
        out.add(last + "," + count + "]");
        Files.writeString(Path.of(args[0]), "{\"attributes\":" + attributes + ",\"states\":" + out + "}");
    }
}
