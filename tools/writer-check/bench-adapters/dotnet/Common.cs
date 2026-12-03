static class W
{
    public static string Name(long i) => $"Customer {i}";
    public static string Arabic(long i) => $"العميل رقم {i} في الرياض";
    public static double Amount(long i) => (i % 10000) * 1.25;
    public static readonly string[] Head = { "id", "name", "الاسم", "amount", "date", "paid" };
}
