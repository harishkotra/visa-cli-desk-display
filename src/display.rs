mod font;

use std::ptr::{self, NonNull};

use anyhow::{anyhow, Context, Result};
use esp_idf_sys::*;

use esp_idf_hal::units::Hertz;
#[cfg(feature = "diy")]
use esp_idf_hal::{
    gpio::Gpio42,
    ledc::{config::TimerConfig, LedcDriver, LedcTimerDriver, LEDC, TIMER0},
    spi::SPI3,
};
#[cfg(not(feature = "diy"))]
use esp_idf_hal::{
    gpio::{Gpio41, Gpio45, Gpio48, Output, PinDriver},
    i2c::{I2cConfig, I2cDriver, I2C0},
};

const HEIGHT: usize = 240;
const BAND: usize = 20;
const MARGIN: usize = 12;
const CHAR_WIDTH: usize = 9;
#[cfg(feature = "diy")]
const WIDTH: usize = 240;
#[cfg(not(feature = "diy"))]
const WIDTH: usize = 320;
#[cfg(feature = "diy")]
pub const PROFILE: &str = "EchoKit DIY / SPI";
#[cfg(not(feature = "diy"))]
pub const PROFILE: &str = "EchoKit Box / i80";
const TRANSFER_BYTES: usize = WIDTH * BAND * size_of::<u16>();

const BACKGROUND: u16 = 0x10a3;
const TEXT: u16 = 0xef7d;
const MUTED: u16 = 0x9cf3;
const GREEN: u16 = 0x5e38;
const BLUE: u16 = 0x6ddf;
const RED: u16 = 0xfbaf;

pub enum Tone {
    Working,
    Ready,
    Error,
}

pub struct Display {
    io: esp_lcd_panel_io_handle_t,
    panel: esp_lcd_panel_handle_t,
    pixels: Option<NonNull<u16>>,
    #[cfg(not(feature = "diy"))]
    bus: esp_lcd_i80_bus_handle_t,
    #[cfg(not(feature = "diy"))]
    _read_strobe: PinDriver<'static, Gpio41, Output>,
    #[cfg(feature = "diy")]
    spi_initialized: bool,
    #[cfg(feature = "diy")]
    _backlight: Option<(LedcDriver<'static>, LedcTimerDriver<'static, TIMER0>)>,
}

impl Display {
    #[cfg(not(feature = "diy"))]
    pub fn new(read_strobe: Gpio41, i2c0: I2C0, sda: Gpio48, scl: Gpio45) -> Result<Self> {
        // Match the Box's XL9555 bus speed.
        let i2c_config = I2cConfig::new().baudrate(Hertz(400_000));
        let mut expander = I2cDriver::new(i2c0, sda, scl, &i2c_config)
            .context("Initialize Box I2C on SDA GPIO48 and SCL GPIO45")?;
        box_backlight(&mut expander, false).context("Prepare Box backlight")?;

        let mut read_strobe = PinDriver::output(read_strobe)?;
        read_strobe.set_high()?;
        let mut display = Self {
            bus: ptr::null_mut(),
            io: ptr::null_mut(),
            panel: ptr::null_mut(),
            pixels: None,
            _read_strobe: read_strobe,
        };

        // EchoKit Box: ST7789 over an 8-bit i80 bus, with RD held high.
        let mut bus_config = esp_lcd_i80_bus_config_t {
            clk_src: soc_periph_lcd_clk_src_t_LCD_CLK_SRC_DEFAULT,
            dc_gpio_num: 2,
            wr_gpio_num: 42,
            bus_width: 8,
            max_transfer_bytes: TRANSFER_BYTES,
            sram_trans_align: 4,
            ..Default::default()
        };
        bus_config.data_gpio_nums[..8].copy_from_slice(&[40, 39, 38, 12, 11, 10, 9, 46]);
        bus_config.__bindgen_anon_1.dma_burst_size = 64;
        let mut io_config = esp_lcd_panel_io_i80_config_t {
            cs_gpio_num: 1,
            pclk_hz: 10_000_000,
            trans_queue_depth: 1,
            lcd_cmd_bits: 8,
            lcd_param_bits: 8,
            ..Default::default()
        };
        io_config.dc_levels.set_dc_data_level(1);
        io_config.flags.set_swap_color_bytes(1);

        unsafe {
            esp!(esp_lcd_new_i80_bus(&bus_config, &mut display.bus))
                .context("Initialize i80 LCD bus")?;
            esp!(esp_lcd_new_panel_io_i80(
                display.bus,
                &io_config,
                &mut display.io
            ))
            .context("Attach i80 LCD panel IO")?;
            display.pixels = NonNull::new(
                esp_lcd_i80_alloc_draw_buffer(display.io, TRANSFER_BYTES, MALLOC_CAP_DMA).cast(),
            );
        }
        display.init_panel(-1, false)?;
        // This panel uses 0x65 for RGB565 over its MCU interface.
        display.command(0x3a, &[0x65])?;
        unsafe {
            esp!(esp_lcd_panel_swap_xy(display.panel, true))?;
            esp!(esp_lcd_panel_mirror(display.panel, true, false))?;
        }
        display.start_panel()?;
        box_backlight(&mut expander, true).context("Enable Box backlight")?;
        Ok(display)
    }

    #[cfg(feature = "diy")]
    pub fn new(_spi3: SPI3, ledc: LEDC, backlight_pin: Gpio42) -> Result<Self> {
        let timer = LedcTimerDriver::new(ledc.timer0, &TimerConfig::new().frequency(Hertz(5000)))
            .context("Initialize DIY backlight timer")?;
        let mut backlight = LedcDriver::new(ledc.channel0, &timer, backlight_pin)
            .context("Initialize DIY backlight on GPIO42")?;
        let mut display = Self {
            io: ptr::null_mut(),
            panel: ptr::null_mut(),
            pixels: None,
            spi_initialized: false,
            _backlight: None,
        };

        // EchoKit DIY: 240×240 ST7789 over SPI3.
        let mut bus_config = spi_bus_config_t {
            sclk_io_num: 21,
            data4_io_num: -1,
            data5_io_num: -1,
            data6_io_num: -1,
            data7_io_num: -1,
            max_transfer_sz: TRANSFER_BYTES as i32,
            ..Default::default()
        };
        bus_config.__bindgen_anon_1.mosi_io_num = 47;
        bus_config.__bindgen_anon_2.miso_io_num = -1;
        bus_config.__bindgen_anon_3.quadwp_io_num = -1;
        bus_config.__bindgen_anon_4.quadhd_io_num = -1;
        let io_config = esp_lcd_panel_io_spi_config_t {
            cs_gpio_num: 41,
            dc_gpio_num: 40,
            spi_mode: 3,
            pclk_hz: 40_000_000,
            trans_queue_depth: 1,
            lcd_cmd_bits: 8,
            lcd_param_bits: 8,
            ..Default::default()
        };
        unsafe {
            esp!(spi_bus_initialize(
                spi_host_device_t_SPI3_HOST,
                &bus_config,
                spi_common_dma_t_SPI_DMA_CH_AUTO,
            ))
            .context("Initialize LCD SPI3 bus")?;
            display.spi_initialized = true;
            esp!(esp_lcd_new_panel_io_spi(
                spi_host_device_t_SPI3_HOST as _,
                &io_config,
                &mut display.io,
            ))
            .context("Attach SPI LCD panel IO")?;
            display.pixels = NonNull::new(
                heap_caps_calloc(1, TRANSFER_BYTES, MALLOC_CAP_DMA | MALLOC_CAP_INTERNAL).cast(),
            );
        }
        display.init_panel(45, true)?;
        display.start_panel()?;
        backlight
            .set_duty(backlight.get_max_duty() * 70 / 100)
            .context("Enable DIY backlight")?;
        display._backlight = Some((backlight, timer));
        Ok(display)
    }

    fn init_panel(&mut self, reset_gpio_num: i32, little_endian: bool) -> Result<()> {
        let mut config = esp_lcd_panel_dev_config_t {
            reset_gpio_num,
            bits_per_pixel: 16,
            ..Default::default()
        };
        config.__bindgen_anon_1.rgb_ele_order = lcd_rgb_element_order_t_LCD_RGB_ELEMENT_ORDER_RGB;
        if little_endian {
            config.data_endian = lcd_rgb_data_endian_t_LCD_RGB_DATA_ENDIAN_LITTLE;
        }
        unsafe {
            esp!(esp_lcd_new_panel_st7789(self.io, &config, &mut self.panel))
                .context("Create ST7789 driver")?;
            esp!(esp_lcd_panel_reset(self.panel)).context("Reset ST7789")?;
            esp!(esp_lcd_panel_init(self.panel)).context("Initialize ST7789")?;
            esp!(esp_lcd_panel_invert_color(self.panel, true)).context("Set ST7789 polarity")?;
        }
        Ok(())
    }

    fn start_panel(&mut self) -> Result<()> {
        self.show(Tone::Working, "Starting", "", "")
            .context("Draw LCD startup screen")?;
        esp!(unsafe { esp_lcd_panel_disp_on_off(self.panel, true) }).context("Enable LCD panel")?;
        Ok(())
    }

    pub fn show(&mut self, tone: Tone, title: &str, detail: &str, hint: &str) -> Result<()> {
        let accent = match tone {
            Tone::Working => BLUE,
            Tone::Ready => GREEN,
            Tone::Error => RED,
        };
        let line_capacity = |scale| (WIDTH - 2 * MARGIN) / (CHAR_WIDTH * scale);
        let full_size = wrap(detail, line_capacity(2), 6);
        let (body, body_scale) = if full_size.1 {
            (wrap(detail, line_capacity(1), 6).0, 1)
        } else {
            (full_size.0, 2)
        };
        let title_scale = if title.chars().count() <= line_capacity(2) {
            2
        } else {
            1
        };
        let buffer = self
            .pixels
            .ok_or_else(|| anyhow!("LCD DMA buffer unavailable"))?;
        for band in 0..HEIGHT / BAND {
            // The previous band finished before reaching this point.
            let pixels = unsafe { std::slice::from_raw_parts_mut(buffer.as_ptr(), WIDTH * BAND) };
            pixels.fill(BACKGROUND);
            match band {
                0 => draw_text(pixels, "VisaCLI", 2, TEXT),
                2 => draw_text(pixels, title, title_scale, accent),
                4..=9 => {
                    if let Some(line) = body.get(band - 4) {
                        draw_text(pixels, line, body_scale, TEXT);
                    }
                }
                11 => draw_text(pixels, hint, 1, MUTED),
                _ => {}
            }
            let top = (band * BAND) as i32;
            esp!(unsafe {
                esp_lcd_panel_draw_bitmap(
                    self.panel,
                    0,
                    top,
                    WIDTH as i32,
                    top + BAND as i32,
                    buffer.as_ptr().cast(),
                )
            })?;
            // ESP-IDF drains queued color transfers before transmitting a command.
            // ST7789 NOP lets us reuse the DMA buffer without changing panel state.
            self.command(0x00, &[])?;
        }
        Ok(())
    }

    fn command(&self, command: i32, data: &[u8]) -> Result<()> {
        esp!(unsafe {
            esp_lcd_panel_io_tx_param(self.io, command, data.as_ptr().cast(), data.len())
        })?;
        Ok(())
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        unsafe {
            if !self.io.is_null() && self.command(0x00, &[]).is_err() {
                // Leave the DMA buffer allocated if transfer completion is unknown.
                self.pixels = None;
            }
            if !self.panel.is_null() {
                esp_lcd_panel_del(self.panel);
            }
            if !self.io.is_null() {
                esp_lcd_panel_io_del(self.io);
            }
            if let Some(pixels) = self.pixels.take() {
                heap_caps_free(pixels.as_ptr().cast());
            }
            #[cfg(not(feature = "diy"))]
            if !self.bus.is_null() {
                esp_lcd_del_i80_bus(self.bus);
            }
            #[cfg(feature = "diy")]
            if self.spi_initialized {
                spi_bus_free(spi_host_device_t_SPI3_HOST);
            }
        }
    }
}

#[cfg(not(feature = "diy"))]
fn box_backlight(expander: &mut I2cDriver<'_>, on: bool) -> Result<()> {
    const ADDRESS: u8 = 0x20;
    const OUTPUT_PORT_0: u8 = 2;
    const CONFIG_PORT_0: u8 = 6;
    const BACKLIGHT: u8 = 1 << 7;
    let timeout = esp_idf_hal::delay::TickType::new_millis(100).0;
    let mut register = [0];
    expander
        .write_read(ADDRESS, &[OUTPUT_PORT_0], &mut register, timeout)
        .context("Read XL9555 output at I2C address 0x20")?;
    let output = (register[0] & !BACKLIGHT) | if on { BACKLIGHT } else { 0 };
    expander
        .write(ADDRESS, &[OUTPUT_PORT_0, output], timeout)
        .context("Set XL9555 backlight output level")?;
    expander
        .write_read(ADDRESS, &[CONFIG_PORT_0], &mut register, timeout)
        .context("Read XL9555 pin directions")?;
    expander
        .write(ADDRESS, &[CONFIG_PORT_0, register[0] & !BACKLIGHT], timeout)
        .context("Set XL9555 backlight pin to output")?;
    Ok(())
}

fn draw_text(pixels: &mut [u16], text: &str, scale: usize, color: u16) {
    let y_offset = (BAND - 8 * scale) / 2;
    let max_chars = (WIDTH - 2 * MARGIN) / (CHAR_WIDTH * scale);
    for (column, character) in text.chars().take(max_chars).enumerate() {
        let glyph = if (' '..='~').contains(&character) {
            character
        } else {
            '?'
        };
        let x_offset = MARGIN + column * CHAR_WIDTH * scale;
        for (row, bits) in font::ASCII[glyph as usize - b' ' as usize]
            .into_iter()
            .enumerate()
        {
            for bit in 0..8 {
                if bits & (1 << bit) != 0 {
                    let x = x_offset + bit * scale;
                    for y in y_offset + row * scale..y_offset + (row + 1) * scale {
                        pixels[y * WIDTH + x..y * WIDTH + x + scale].fill(color);
                    }
                }
            }
        }
    }
}

// Wrap words and split oversized tokens, keeping explicit line breaks.
fn wrap(text: &str, width: usize, max_lines: usize) -> (Vec<String>, bool) {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        let mut used = 0;
        for word in paragraph.split_whitespace() {
            let len = word.chars().count();
            if used > 0 && used + 1 + len > width {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            if used > 0 {
                line.push(' ');
                used += 1;
            }
            for character in word.chars() {
                if used == width {
                    lines.push(std::mem::take(&mut line));
                    used = 0;
                }
                line.push(character);
                used += 1;
            }
        }
        lines.push(line);
    }
    let overflow = lines.len() > max_lines;
    if overflow {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            *last = last.chars().take(width - 3).collect();
            last.push_str("...");
        }
    }
    (lines, overflow)
}
