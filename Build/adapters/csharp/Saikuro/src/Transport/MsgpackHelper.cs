using System.Collections;
using MessagePack;

namespace Saikuro;

internal static class MsgpackHelper
{
    internal static byte[] Encode(Dictionary<string, object?> obj)
    {
        var writer = new MessagePackWriter();
        try
        {
            WriteObject(ref writer, obj);
            return writer.ToArray();
        }
        finally
        {
            writer.Dispose();
        }
    }

    internal static Dictionary<string, object?> Decode(ReadOnlyMemory<byte> bytes)
    {
        var reader = new MessagePackReader(bytes);
        try
        {
            var result = ReadObject(ref reader);
            return result as Dictionary<string, object?>
                ?? throw new InvalidDataException("MessagePack root is not a map");
        }
        finally
        {
            reader.Dispose();
        }
    }

    private static void WriteObject(ref MessagePackWriter writer, object? value)
    {
        if (value is null)
        {
            writer.WriteNil();
            return;
        }

        switch (value)
        {
            case string s:
                writer.WriteString(s);
                return;
            case bool b:
                writer.WriteBoolean(b);
                return;
            case int n:
                writer.WriteInt32(n);
                return;
            case long n:
                writer.WriteInt64(n);
                return;
            case short n:
                writer.WriteInt16(n);
                return;
            case byte n:
                writer.WriteByte(n);
                return;
            case sbyte n:
                writer.WriteSByte(n);
                return;
            case ushort n:
                writer.WriteUInt16(n);
                return;
            case uint n:
                writer.WriteUInt32(n);
                return;
            case ulong n:
                writer.WriteUInt64(n);
                return;
            case float f:
                writer.WriteSingle(f);
                return;
            case double d:
                writer.WriteDouble(d);
                return;
            case byte[] bin:
                writer.WriteBinary(bin);
                return;
        }

        if (value is IDictionary dict)
        {
            writer.WriteMapHeader(dict.Count);
            foreach (DictionaryEntry entry in dict)
            {
                WriteObject(ref writer, entry.Key);
                WriteObject(ref writer, entry.Value);
            }
            return;
        }

        if (value is IList list)
        {
            writer.WriteArrayHeader(list.Count);
            foreach (var item in list)
            {
                WriteObject(ref writer, item);
            }
            return;
        }

        throw new MessagePackSerializationException(
            $"Type {value.GetType()} is not supported by MsgpackHelper");
    }

    private static object? ReadObject(ref MessagePackReader reader)
    {
        switch (reader.NextMessagePackType)
        {
            case MessagePackType.Nil:
                if (!reader.TryReadNil())
                {
                    throw new MessagePackSerializationException("Expected a nil value");
                }
                return null;

            case MessagePackType.Boolean:
                return reader.ReadBoolean();

            case MessagePackType.Integer:
                return reader.ReadInt64();

            case MessagePackType.Float:
                if (!reader.TryPeek(out var code))
                {
                    throw new MessagePackSerializationException("Expected a float payload");
                }
                return code == MessagePackCode.Float32
                    ? reader.ReadSingle()
                    : reader.ReadDouble();

            case MessagePackType.String:
                return reader.ReadString();

            case MessagePackType.Binary:
                return reader.ReadBinary();

            case MessagePackType.Array:
                {
                    var count = reader.ReadArrayHeader();
                    var arr = new object?[count];
                    for (var i = 0; i < count; i++)
                    {
                        arr[i] = ReadObject(ref reader);
                    }
                    return arr;
                }

            case MessagePackType.Map:
                {
                    var count = reader.ReadMapHeader();
                    var dict = new Dictionary<string, object?>(count);
                    for (var i = 0; i < count; i++)
                    {
                        var key = ReadObject(ref reader);
                        var value = ReadObject(ref reader);
                        dict.Add(key as string ?? throw new MessagePackSerializationException("Map key is not a string"), value);
                    }
                    return dict;
                }

            default:
                throw new MessagePackSerializationException(
                    $"Unsupported MessagePack type: {reader.NextMessagePackType}");
        }
    }
}
