import java.io.*;
import java.nio.charset.StandardCharsets;
import java.time.LocalDate;
import java.util.Properties;
import org.apache.commons.csv.CSVFormat;
import org.apache.commons.csv.CSVPrinter;
import org.apache.poi.ss.usermodel.*;
import org.apache.poi.xssf.streaming.SXSSFWorkbook;
import org.apache.poi.xssf.usermodel.*;
import org.apache.poi.xwpf.usermodel.*;

/** java Bench <poi-sxssf|poi-xssf|poi-xwpf|commons-csv|version> <rows> <out>: the benchmark workloads. */
public class Bench {
    static String name(long i) { return "Customer " + i; }
    static String arabic(long i) { return "العميل رقم " + i + " في الرياض"; }
    static double amount(long i) { return (i % 10000) * 1.25; }
    static final String[] HEAD = {"id", "name", "الاسم", "amount", "date", "paid"};

    static void xlsx(Workbook wb, int rows, String out) throws Exception {
        Sheet sh = wb.createSheet("Sheet1");
        sh.setRightToLeft(true);
        DataFormat df = wb.createDataFormat();
        CellStyle money = wb.createCellStyle();
        money.setDataFormat(df.getFormat("#,##0.00"));
        CellStyle date = wb.createCellStyle();
        date.setDataFormat(df.getFormat("dd/mm/yyyy"));
        Row h = sh.createRow(0);
        for (int c = 0; c < HEAD.length; c++) h.createCell(c).setCellValue(HEAD[c]);
        for (int i = 0; i < rows; i++) {
            Row r = sh.createRow(i + 1);
            r.createCell(0).setCellValue((double) i);
            r.createCell(1).setCellValue(name(i));
            r.createCell(2).setCellValue(arabic(i));
            Cell a = r.createCell(3); a.setCellValue(amount(i)); a.setCellStyle(money);
            Cell d = r.createCell(4); d.setCellValue(LocalDate.of(2026, i % 12 + 1, i % 28 + 1)); d.setCellStyle(date);
            r.createCell(5).setCellValue(i % 2 == 0);
        }
        try (OutputStream o = new BufferedOutputStream(new FileOutputStream(out))) { wb.write(o); }
        wb.close();
    }

    static void docx(int rows, String out) throws Exception {
        try (XWPFDocument d = new XWPFDocument()) {
            for (int i = 0; i < rows; i++) {
                if (i % 200 == 0) {
                    XWPFParagraph hp = d.createParagraph();
                    hp.setStyle("Heading1");
                    hp.createRun().setText("Section " + i);
                    XWPFTable t = d.createTable(20, 5);
                    for (int r = 0; r < 20; r++)
                        for (int c = 0; c < 5; c++) t.getRow(r).getCell(c).setText("r" + r + "c" + c);
                }
                XWPFParagraph p = d.createParagraph();
                if (i % 2 == 0) {
                    p.createRun().setText(String.format("%s paid %.2f on time. ", name(i), amount(i)));
                    XWPFRun b = p.createRun(); b.setBold(true); b.setText("Bold part.");
                } else {
                    p.createRun().setText(arabic(i));
                }
            }
            try (OutputStream o = new BufferedOutputStream(new FileOutputStream(out))) { d.write(o); }
        }
    }

    static void csv(int rows, String out) throws Exception {
        try (Writer w = new BufferedWriter(new OutputStreamWriter(new FileOutputStream(out), StandardCharsets.UTF_8), 1 << 20)) {
            w.write('﻿');
            CSVPrinter p = new CSVPrinter(w, CSVFormat.DEFAULT);
            p.printRecord((Object[]) HEAD);
            for (int i = 0; i < rows; i++)
                p.printRecord(i, name(i), arabic(i), String.format("%.2f", amount(i)),
                        String.format("2026-%02d-%02d", i % 12 + 1, i % 28 + 1), String.valueOf(i % 2 == 0));
            p.flush();
        }
    }

    public static void main(String[] a) throws Exception {
        if (a[0].equals("version")) {
            Properties p = new Properties();
            try (InputStream in = Bench.class.getResourceAsStream("/versions.properties")) { p.load(in); }
            System.out.println("{\"poi\":\"" + p.getProperty("poi") + "\",\"commons-csv\":\"" + p.getProperty("commons-csv")
                    + "\",\"java\":\"" + System.getProperty("java.version") + "\"}");
            return;
        }
        int rows = Integer.parseInt(a[1]);
        switch (a[0]) {
            case "poi-sxssf" -> xlsx(new SXSSFWorkbook(100), rows, a[2]);
            case "poi-xssf" -> xlsx(new XSSFWorkbook(), rows, a[2]);
            case "poi-xwpf" -> docx(rows, a[2]);
            case "commons-csv" -> csv(rows, a[2]);
            default -> { System.err.println("unknown writer"); System.exit(2); }
        }
    }
}
