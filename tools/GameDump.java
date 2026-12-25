// Writes the block shapes, entity sizes and item names of an installed game as JSON, for
// tools/gen_data.js:  java -cp <game classpath> tools/GameDump.java <output.json>

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.LinkedHashMap;
import java.util.StringJoiner;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.locale.Language;
import net.minecraft.server.Bootstrap;
import net.minecraft.tags.FluidTags;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;

public class GameDump {
    // Tags are not loaded outside a running server, so climbable blocks are asked for by name.
    static final java.util.Set<String> CLIMBABLE = java.util.Set.of("ladder", "vine", "scaffolding", "weeping_vines",
        "weeping_vines_plant", "twisting_vines", "twisting_vines_plant", "cave_vines", "cave_vines_plant");

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var shapes = new LinkedHashMap<String, Integer>();
        var states = new StringJoiner(",\n", "[", "]");
        for (var state : Block.BLOCK_STATE_REGISTRY) {
            var boxes = new StringJoiner(",", "[", "]");
            for (var b : state.getCollisionShape(EmptyBlockGetter.INSTANCE, BlockPos.ZERO).toAabbs()) {
                boxes.add("[%s,%s,%s,%s,%s,%s]".formatted(b.minX, b.minY, b.minZ, b.maxX, b.maxY, b.maxZ));
            }
            var shape = shapes.computeIfAbsent(boxes.toString(), k -> shapes.size());
            var fluid = state.getFluidState();
            var falling = fluid.hasProperty(BlockStateProperties.FALLING) && fluid.getValue(BlockStateProperties.FALLING);
            var lava = fluid.typeHolder().unwrapKey().orElseThrow().identifier().getPath().endsWith("lava");
            var level = fluid.isEmpty() ? 0 : (lava ? 128 : 0) | (falling ? 64 : 0) | fluid.getAmount();
            var block = state.getBlock();
            var name = BuiltInRegistries.BLOCK.getKey(block).getPath();
            var drag = state.hasProperty(BlockStateProperties.DRAG) && state.getValue(BlockStateProperties.DRAG);
            states.add("[\"%s\",%d,%d,%s,%s,%s,%s,%s]".formatted(name, shape, level, block.getFriction(),
                block.getSpeedFactor(), block.getJumpFactor(), drag, CLIMBABLE.contains(name)));
        }
        var entities = new StringJoiner(",\n", "[", "]");
        for (var type : BuiltInRegistries.ENTITY_TYPE) {
            entities.add("[%d,\"%s\",%s,%s]".formatted(BuiltInRegistries.ENTITY_TYPE.getId(type),
                BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath(), type.getWidth(), type.getHeight()));
        }
        var items = new StringJoiner(",\n", "[", "]");
        for (var item : BuiltInRegistries.ITEM) {
            items.add("\"" + Language.getInstance().getOrDefault(item.getDescriptionId()).replace("\"", "\\\"") + "\"");
        }
        Files.writeString(Path.of(args[0]), "{\"states\":" + states + ",\"shapes\":[" + String.join(",", shapes.keySet())
            + "],\"entities\":" + entities + ",\"items\":" + items + "}");
    }
}
