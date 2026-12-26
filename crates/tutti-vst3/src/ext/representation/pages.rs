//! Reading the XML of a representation.

use std::str::FromStr;

use quick_xml::Reader;
use quick_xml::escape::unescape;
use quick_xml::events::{BytesStart, Event};
use tutti_param::ParamId;
use tutti_vst3_sys::Steinberg::tresult;

use super::{PluginXmlRepresentation, RepresentationInfo};
use crate::error::{Call, Error, ErrorKind};
use crate::id::{UnitId, param_id};
use crate::plugin::Main;
use crate::tresult::{Reading, read};

/// How a plugin lays out its knobs on a remote control, read from its XML.
///
/// [`PluginXmlRepresentation::read`] gives one, and [`str::parse`] reads one from the XML text.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{LayerKind, Representation};
///
/// let xml = r#"<vstXML version="1.0"><representation name="Generic 8 Cells" vendor="" version="">
///     <page name="Main"><cell><layer type="knob" parameterID="7"/></cell><cell/></page>
/// </representation></vstXML>"#;
/// let representation: Representation = xml.parse()?;
/// let page = &representation.pages[0];
/// assert_eq!((page.name.as_str(), page.cells.len()), ("Main", 2));
/// assert_eq!(page.cells[0].layers[0].kind, Some(LayerKind::Knob));
/// # Ok::<(), tutti_vst3::Error>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Representation {
    /// The pages, in the order to page through them.
    pub pages: Vec<RepresentationPage>,
}

/// What the remote shows at once: one page of a [`Representation`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RepresentationPage {
    /// The page's name; empty if the plugin gives none.
    pub name: String,
    /// The unit the page is about, if the plugin says.
    pub unit: Option<UnitId>,
    /// The cells in order, those of cell groups among them. An empty one leaves a gap on the
    /// remote.
    pub cells: Vec<RepresentationCell>,
}

/// One place on the remote, such as a knob with the display above it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RepresentationCell {
    /// What is in the place.
    pub layers: Vec<RepresentationLayer>,
}

/// One control or display of a [`RepresentationCell`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RepresentationLayer {
    /// What it is; `None` for a type the SDK does not name.
    pub kind: Option<LayerKind>,
    /// Its parameter, if it has one.
    pub param: Option<ParamId>,
    /// Its titles, from the longest to the shortest.
    pub titles: Vec<String>,
}

/// What a [`RepresentationLayer`] is: a knob, a switch, a light and so on (`LayerType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum LayerKind {
    /// A knob.
    Knob,
    /// A knob that is pressed and turned.
    PressedKnob,
    /// A knob pressed as a switch.
    SwitchKnob,
    /// An on/off button.
    Switch,
    /// LEDs that show a value.
    Led,
    /// A link to another page.
    Link,
    /// A text display.
    Display,
    /// A fader.
    Fader,
}

impl LayerKind {
    /// The kind `layerTypeFIDString` spells `name`.
    fn from_name(name: &str) -> Option<LayerKind> {
        Some(match name {
            "knob" => LayerKind::Knob,
            "pressedKnob" => LayerKind::PressedKnob,
            "switchKnob" => LayerKind::SwitchKnob,
            "switch" => LayerKind::Switch,
            "LED" => LayerKind::Led,
            "link" => LayerKind::Link,
            "display" => LayerKind::Display,
            "fader" => LayerKind::Fader,
            _ => return None,
        })
    }

    /// Returns whether the user changes a value with it, and does not only see one.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::LayerKind;
    ///
    /// assert!(LayerKind::Fader.is_control());
    /// assert!(!LayerKind::Led.is_control());
    /// ```
    #[must_use]
    pub const fn is_control(self) -> bool {
        match self {
            LayerKind::Knob
            | LayerKind::PressedKnob
            | LayerKind::SwitchKnob
            | LayerKind::Switch
            | LayerKind::Fader => true,
            LayerKind::Led | LayerKind::Link | LayerKind::Display => false,
        }
    }
}

impl<C: Main> PluginXmlRepresentation<'_, C> {
    /// Returns the layout for the remote `info`, or `None` if the plugin has none for it.
    ///
    /// It has none when it answers `kResultFalse`, `kInvalidArgument` or `kNotImplemented`.
    ///
    /// # Errors
    ///
    /// Those of [`write`](Self::write) for another answer, and those of parsing the XML
    /// ([`Representation::from_str`](std::str::FromStr::from_str)): [`ErrorKind::Malformed`] for
    /// text that is not such XML, and [`ErrorKind::Unsupported`] for a layout made from templates.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::RepresentationInfo;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
    /// # set(tutti_vst3_test_plugin::extras::extra_ext::XML);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let layouts = plugin.xml_representation().ok_or("no layouts")?;
    /// let generic = layouts.read(&RepresentationInfo::generic(8))?.ok_or("none")?;
    /// assert_eq!(generic.pages[0].name, "Main Page");
    /// // The second place of the page is left empty.
    /// assert!(generic.pages[0].cells[1].layers.is_empty());
    /// // This plugin has nothing for a remote of the vendor "Nobody".
    /// assert!(layouts.read(&RepresentationInfo::new("Nobody"))?.is_none());
    /// # Ok(())
    /// # }
    /// ```
    pub fn read(&self, info: &RepresentationInfo) -> Result<Option<Representation>, Error> {
        let mut xml = Vec::new();
        match self.write(info, &mut xml) {
            Ok(()) => {}
            Err(error) if error.tresult().is_some_and(is_none) => return Ok(None),
            Err(error) => return Err(error),
        }
        let xml = String::from_utf8(xml).map_err(|e| {
            let what = "the representation is not UTF-8";
            Error::with_source(Call::XmlRepresentation, ErrorKind::Malformed, what, e)
        })?;
        xml.parse().map(Some)
    }
}

/// Whether a plugin that answers `result` has no representation for the remote.
fn is_none(result: tresult) -> bool {
    matches!(
        read(result),
        Reading::False | Reading::InvalidArgument | Reading::NotImplemented
    )
}

impl FromStr for Representation {
    type Err = Error;

    /// Reads the first `representation` element of the XML.
    ///
    /// See [`Representation`] for an example.
    ///
    /// A `&` that starts no entity stands for itself: the SDK's `XmlRepresentationHelper` writes
    /// names as they are.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Malformed`]: the text is not such XML.
    /// - [`ErrorKind::Unsupported`]: a page, cell group or cell is made from a template. The SDK
    ///   names templates and does not say how they work.
    fn from_str(xml: &str) -> Result<Representation, Error> {
        let mut reader = Reader::from_str(xml);
        reader.config_mut().allow_dangling_amp = true;
        let mut pages = Pages::default();
        loop {
            match reader.read_event().map_err(not_xml)? {
                Event::Start(tag) if tag.name().as_ref().ends_with("Template") => {
                    reader.read_to_end(tag.name()).map_err(not_xml)?;
                }
                Event::Start(tag) => pages.start(&tag)?,
                Event::Empty(tag) => {
                    pages.start(&tag)?;
                    if pages.end(tag.name().as_ref()) {
                        return Ok(pages.done);
                    }
                }
                Event::End(tag) => {
                    if pages.end(tag.name().as_ref()) {
                        return Ok(pages.done);
                    }
                }
                Event::Text(text) => pages.text(&text),
                Event::CData(text) => pages.text(&text),
                Event::GeneralRef(entity) => {
                    let entity = format!("&{};", &*entity);
                    pages.text(&unescaped(&entity));
                }
                Event::Eof => return Err(malformed("there is no representation element")),
                _ => {}
            }
        }
    }
}

/// The pages read so far, and the elements that are open.
#[derive(Default)]
struct Pages {
    done: Representation,
    /// Inside the `representation` element.
    inside: bool,
    page: Option<RepresentationPage>,
    cell: Option<RepresentationCell>,
    layer: Option<RepresentationLayer>,
    in_title_display: bool,
    title: Option<String>,
}

impl Pages {
    fn start(&mut self, tag: &BytesStart<'_>) -> Result<(), Error> {
        let name = tag.name();
        let name = name.as_ref();
        if name == "representation" {
            if self.inside {
                return Err(malformed("a representation is in another"));
            }
            self.inside = true;
            return Ok(());
        }
        if !self.inside {
            return Ok(());
        }
        if matches!(name, "page" | "cellGroup" | "cell") && attribute(tag, "template")?.is_some() {
            return Err(Error::new(
                Call::XmlRepresentation,
                ErrorKind::Unsupported,
                "the representation is made from templates",
            ));
        }
        match name {
            "page" if self.page.is_some() => return Err(malformed("a page is in another")),
            "page" => {
                self.page = Some(RepresentationPage {
                    name: attribute(tag, "name")?.unwrap_or_default(),
                    unit: number(tag, "unitID")?.and_then(UnitId::new),
                    cells: Vec::new(),
                });
            }
            "cell" if self.page.is_none() => return Err(malformed("a cell is in no page")),
            "cell" if self.cell.is_some() => return Err(malformed("a cell is in another")),
            "cell" => self.cell = Some(RepresentationCell::default()),
            "layer" if self.cell.is_none() => return Err(malformed("a layer is in no cell")),
            "layer" if self.layer.is_some() => return Err(malformed("a layer is in another")),
            "layer" => {
                self.layer = Some(RepresentationLayer {
                    kind: attribute(tag, "type")?.and_then(|name| LayerKind::from_name(&name)),
                    param: number(tag, "parameterID")?.and_then(|id| param_id(id.cast_unsigned())),
                    titles: Vec::new(),
                });
            }
            "titleDisplay" => self.in_title_display = true,
            "name" if self.in_title_display => self.title = Some(String::new()),
            _ => {}
        }
        Ok(())
    }

    /// Ends an element; true for the `representation`. The reader has checked that it is the one
    /// open.
    fn end(&mut self, name: &str) -> bool {
        match name {
            "page" => self.done.pages.extend(self.page.take()),
            "cell" => {
                if let Some(page) = &mut self.page {
                    page.cells.extend(self.cell.take());
                }
            }
            "layer" => {
                if let Some(cell) = &mut self.cell {
                    cell.layers.extend(self.layer.take());
                }
            }
            "titleDisplay" => self.in_title_display = false,
            "name" => {
                if let (Some(layer), Some(title)) = (&mut self.layer, self.title.take()) {
                    layer.titles.push(title.trim().to_owned());
                }
            }
            _ => {}
        }
        name == "representation"
    }

    fn text(&mut self, text: &str) {
        if let Some(title) = &mut self.title {
            title.push_str(text);
        }
    }
}

/// The value of the attribute `name` of `tag`.
fn attribute(tag: &BytesStart<'_>, name: &str) -> Result<Option<String>, Error> {
    let Some(attribute) = tag.try_get_attribute(name).map_err(not_xml)? else {
        return Ok(None);
    };
    Ok(Some(unescaped(&attribute.value)))
}

/// The attribute `name` of `tag` as a 32-bit number, signed or not.
fn number(tag: &BytesStart<'_>, name: &str) -> Result<Option<i32>, Error> {
    let Some(text) = attribute(tag, name)? else {
        return Ok(None);
    };
    let text = text.trim();
    let signed = text.parse::<i32>();
    let number = signed.or_else(|_| text.parse::<u32>().map(u32::cast_signed));
    number
        .map(Some)
        .map_err(|_| malformed("an id is not a 32-bit number"))
}

/// `text` with its entities replaced. A `&` that starts none stands for itself.
fn unescaped(text: &str) -> String {
    let mut parts = text.split('&');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let entity = part.find(';').map(|end| part.split_at(end + 1));
        match entity.map(|(name, rest)| (unescape(&format!("&{name}")).map(String::from), rest)) {
            Some((Ok(replaced), rest)) => {
                out.push_str(&replaced);
                out.push_str(rest);
            }
            _ => {
                out.push('&');
                out.push_str(part);
            }
        }
    }
    out
}

fn malformed(what: &'static str) -> Error {
    Error::malformed(Call::XmlRepresentation, what)
}

fn not_xml(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    let what = "the representation is not XML";
    Error::with_source(Call::XmlRepresentation, ErrorKind::Malformed, what, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(representation: &str) -> Result<Representation, Error> {
        format!("<vstXML>{representation}</vstXML>").parse()
    }

    fn kind(representation: &str) -> ErrorKind {
        read(representation).unwrap_err().kind()
    }

    /// The parameters of each page, by cell.
    fn params(representation: &Representation) -> Vec<Vec<Vec<Option<u32>>>> {
        let cell = |c: &RepresentationCell| {
            let param = |l: &RepresentationLayer| l.param.map(ParamId::get);
            c.layers.iter().map(param).collect()
        };
        let page = |p: &RepresentationPage| p.cells.iter().map(cell).collect();
        representation.pages.iter().map(page).collect()
    }

    /// In the shape of the example of `ivstrepresentation.h`.
    #[test]
    fn a_document_is_read_with_its_pages_cells_and_layers() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE vstXML PUBLIC "-//Steinberg//DTD VST Remote 1.1//EN" "http://dtd.steinberg.net/VST-Remote-1.1.dtd">
<vstXML version="1.0">
    <plugin classID="341FC5898AAA46A7A506BC0799E882AE" name="Chorus" vendor="Acme"/>
    <originator>Me</originator>
    <!-- a remote of four cells -->
    <representation name="ProductRemote" vendor="HardwareCompany" version="1.0">
        <page name="Root">
            <cell><layer type="knob" parameterID="0">
                <titleDisplay><name>Mix dry/wet</name><name>Mix</name></titleDisplay>
            </layer></cell>
            <cell><layer type="display"></layer></cell>
        </page>
        <page name="Page 2" unitID="3">
            <cell>
                <layer type="LED" ledStyle="spread" parameterID="2"/>
                <layer type="switch" switchStyle="pushIncLooped" parameterID="4"/>
            </cell>
            <cell/>
        </page>
    </representation>
</vstXML>"#;

        let read: Representation = xml.parse().unwrap();

        assert_eq!(
            params(&read),
            [
                vec![vec![Some(0)], vec![None]],
                vec![vec![Some(2), Some(4)], vec![]]
            ]
        );
        assert_eq!(read.pages[0].name, "Root");
        assert_eq!(read.pages[0].unit, None);
        assert_eq!(read.pages[1].unit, UnitId::new(3));
        assert_eq!(
            read.pages[0].cells[0].layers[0].titles,
            ["Mix dry/wet", "Mix"]
        );
        let kinds: Vec<_> = read.pages[1].cells[0]
            .layers
            .iter()
            .map(|l| l.kind)
            .collect();
        assert_eq!(kinds, [Some(LayerKind::Led), Some(LayerKind::Switch)]);
    }

    /// `kNoParamId`, which `XmlRepresentationHelper` prints with `%d`, and an id reserved for the
    /// host.
    #[test]
    fn an_id_a_plugin_may_not_use_is_no_parameter() {
        let read = read(
            r#"<representation><page name=""><cell>
                <layer type="knob" parameterID="-1"/><layer type="knob" parameterID="4294967295"/>
                <layer type="knob" parameterID="2147483647"/>
            </cell></page></representation>"#,
        )
        .unwrap();
        assert_eq!(params(&read), [[[None, None, Some(0x7FFF_FFFF)]]]);
    }

    /// `XmlRepresentationHelper` escapes nothing.
    #[test]
    fn an_ampersand_is_read_escaped_or_not() {
        let read = read(
            r#"<representation><page name="Low & High"/><page name="R&B &amp; Soul"><cell><layer type="knob">
                <titleDisplay><name>A & B</name><name>A &amp; B</name><name><![CDATA[A & B]]></name></titleDisplay>
            </layer></cell></page></representation>"#,
        )
        .unwrap();
        let names: Vec<_> = read.pages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Low & High", "R&B & Soul"]);
        assert_eq!(
            read.pages[1].cells[0].layers[0].titles,
            ["A & B", "A & B", "A & B"]
        );
    }

    #[test]
    fn the_cells_of_a_group_are_cells_of_the_page() {
        let read = read(
            r#"<representation><page name="a">
                <cellGroup name="g"><cell><layer type="fader" parameterID="1"/></cell></cellGroup>
                <cell><layer type="fader" parameterID="2"/></cell>
            </page></representation>"#,
        )
        .unwrap();
        assert_eq!(params(&read), [[[Some(1)], [Some(2)]]]);
    }

    #[test]
    fn a_layer_of_an_unknown_type_is_kept() {
        let read = read(
            r#"<representation><page name="a"><cell><layer type="lever" parameterID="1"/></cell></page></representation>"#,
        )
        .unwrap();
        let layer = &read.pages[0].cells[0].layers[0];
        assert_eq!((layer.kind, layer.param), (None, Some(ParamId::new(1))));
    }

    #[test]
    fn what_is_made_from_a_template_is_unsupported_and_an_unused_template_is_passed_over() {
        let template = r#"<pageTemplate name="t"><cell><layer type="knob" parameterID="9"/></cell></pageTemplate>"#;
        let unused = read(&format!(
            r#"<representation>{template}<page name="a"/></representation>"#
        ));
        assert_eq!(unused.unwrap().pages.len(), 1);
        for used in [
            r#"<page name="a" template="t"/>"#,
            r#"<page name="a"><cellGroup template="t"/></page>"#,
            r#"<page name="a"><cell template="t"/></page>"#,
        ] {
            let used = format!("<representation>{template}{used}</representation>");
            assert_eq!(kind(&used), ErrorKind::Unsupported, "{used}");
        }
    }

    #[test]
    fn what_is_no_representation_is_malformed() {
        for xml in [
            "",
            "<plugin/>",
            "<representation><page name='a'>",
            "<representation><page name='a'></cell></representation>",
            "<representation><cell/></representation>",
            "<representation><page/><cell/></representation>",
            "<representation><page><page/></page></representation>",
            "<representation><page><cell><cell/></cell></page></representation>",
            "<representation><page><cell/><layer/></page></representation>",
            "<representation><page><cell><layer><layer/></layer></cell></page></representation>",
            "<representation><representation/><page/></representation>",
            "<representation><page><layer/></page></representation>",
            "<representation><page><cell><layer parameterID='gain'/></cell></page></representation>",
            "<representation><page><cell><layer parameterID='4294967296'/></cell></page></representation>",
        ] {
            assert_eq!(kind(xml), ErrorKind::Malformed, "{xml}");
        }
        assert_eq!(
            "".parse::<Representation>().unwrap_err().kind(),
            ErrorKind::Malformed
        );
    }

    #[test]
    fn a_name_that_is_no_title_is_passed_over() {
        let read = read(
            r#"<representation><page name="a"><cell><layer type="knob"><name>b</name></layer></cell>
                <name>c</name></page></representation>"#,
        )
        .unwrap();
        assert_eq!(read.pages[0].name, "a");
        assert!(read.pages[0].cells[0].layers[0].titles.is_empty());
    }

    #[test]
    fn a_layer_that_changes_a_value_is_a_control() {
        let is_control = |name| LayerKind::from_name(name).unwrap().is_control();
        for name in ["knob", "pressedKnob", "switchKnob", "switch", "fader"] {
            assert!(is_control(name), "{name}");
        }
        for name in ["LED", "link", "display"] {
            assert!(!is_control(name), "{name}");
        }
    }

    #[test]
    fn a_plugin_that_fails_does_not_say_it_has_none() {
        use tutti_vst3_sys::Steinberg::{
            kInternalError, kInvalidArgument, kNotImplemented, kOutOfMemory, kResultFalse,
        };
        for result in [kResultFalse, kInvalidArgument, kNotImplemented] {
            assert!(is_none(result), "{result}");
        }
        for result in [kInternalError, kOutOfMemory] {
            assert!(!is_none(result), "{result}");
        }
    }
}
