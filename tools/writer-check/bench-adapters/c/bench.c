/* writerbench <rows> <out>: libxlsxwriter (constant_memory) with the benchmark workload. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <xlsxwriter.h>

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "version")) { printf("{\"libxlsxwriter\":\"%s\"}\n", LXW_VERSION); return 0; }
    long rows = atol(argv[1]);
    lxw_workbook_options opt = {.constant_memory = LXW_TRUE};
    lxw_workbook *wb = workbook_new_opt(argv[2], &opt);
    lxw_worksheet *ws = workbook_add_worksheet(wb, "Sheet1");
    lxw_format *money = workbook_add_format(wb); format_set_num_format(money, "#,##0.00");
    lxw_format *date = workbook_add_format(wb); format_set_num_format(date, "dd/mm/yyyy");
    worksheet_right_to_left(ws);
    const char *head[] = {"id", "name", "الاسم", "amount", "date", "paid"};
    for (int c = 0; c < 6; c++) worksheet_write_string(ws, 0, c, head[c], NULL);
    char buf[128];
    for (long i = 0; i < rows; i++) {
        lxw_row_t r = i + 1;
        worksheet_write_number(ws, r, 0, (double)i, NULL);
        snprintf(buf, sizeof buf, "Customer %ld", i);
        worksheet_write_string(ws, r, 1, buf, NULL);
        snprintf(buf, sizeof buf, "العميل رقم %ld في الرياض", i);
        worksheet_write_string(ws, r, 2, buf, NULL);
        worksheet_write_number(ws, r, 3, (double)(i % 10000) * 1.25, money);
        lxw_datetime dt = {2026, (int)(i % 12 + 1), (int)(i % 28 + 1), 0, 0, 0};
        worksheet_write_datetime(ws, r, 4, &dt, date);
        worksheet_write_boolean(ws, r, 5, i % 2 == 0, NULL);
    }
    return workbook_close(wb) == LXW_NO_ERROR ? 0 : 1;
}
