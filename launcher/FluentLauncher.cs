using System;
using System.Collections.Generic;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace Foxhound
{
    sealed class FluentLauncher : Grid
    {
        static readonly Brush BackgroundBrush = ColorBrush("#202020");
        static readonly Brush CardBrush = ColorBrush("#0DFFFFFF");
        static readonly Brush Stroke = ColorBrush("#19000000");
        static readonly Brush TextBrush = ColorBrush("#FFFFFF");
        static readonly Brush Secondary = ColorBrush("#C5FFFFFF");
        static readonly Brush Tertiary = ColorBrush("#9CFFFFFF");
        static readonly Brush AccentBrush = ColorBrush("#9BD8FA");
        static readonly FontFamily UiFont = new FontFamily("Segoe UI Variable Text, Segoe UI");
        static readonly FontFamily Icons = new FontFamily("Segoe Fluent Icons, Segoe MDL2 Assets");

        readonly Store store;
        readonly Card card;
        readonly TextBlock heading;
        readonly ScrollViewer scroll;
        readonly Dictionary<string, Action<int, bool>> choices = new Dictionary<string, Action<int, bool>>();
        readonly Opt[] options;
        readonly TextBlock status;
        readonly TextBlock gamePath = PathText(), streamlinePath = PathText(), cachePath = PathText();
        readonly TextBox extra;
        readonly Action pickGame, pickStreamline, pickCache, recommend;
        bool syncing;

        public FluentLauncher(Store store, Card card, Action drag, Action minimize, Action maximize, Action close, Action launch,
            Action pickGame, Action pickStreamline, Action pickCache, Action recommend, Action controls, Action shortcut, Action logs)
        {
            this.store = store;
            this.card = card;
            this.pickGame = pickGame;
            this.pickStreamline = pickStreamline;
            this.pickCache = pickCache;
            this.recommend = recommend;
            options = Settings.Options(card);
            Resources = (ResourceDictionary)XamlReader.Parse(Styles);
            extra = new TextBox { Style = (Style)Resources["Editor"], Height = 84, AcceptsReturn = true,
                Text = store.Get("extra", "").Replace("\n", "\r\n"), VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
            AutomationProperties.SetName(extra, "Further switches");
            extra.LostFocus += delegate { store.Set("extra", ExtraText.Replace("\r", "")); store.Save(); };
            Background = BackgroundBrush;
            UseLayoutRounding = true;
            TextOptions.SetTextFormattingMode(this, TextFormattingMode.Display);
            RowDefinitions.Add(new RowDefinition { Height = new GridLength(36) });
            RowDefinitions.Add(new RowDefinition());
            RowDefinitions.Add(new RowDefinition { Height = new GridLength(56) });

            DockPanel title = new DockPanel();
            StackPanel caption = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right };
            caption.Children.Add(CaptionButton("\uE921", "Minimize", minimize));
            caption.Children.Add(CaptionButton("\uE922", "Maximize or restore", maximize));
            caption.Children.Add(CaptionButton("\uE8BB", "Close", close));
            DockPanel.SetDock(caption, Dock.Right);
            title.Children.Add(caption);
            DockPanel app = new DockPanel { Background = Brushes.Transparent };
            Image logo = new Image { Source = AppMark, Width = 16, Height = 16 };
            logo.Margin = new Thickness(15, 0, 10, 0);
            app.Children.Add(logo);
            app.Children.Add(Text("Frosthound Settings", 12, TextBrush));
            app.MouseLeftButtonDown += delegate(object sender, MouseButtonEventArgs e)
            {
                if (e.ClickCount == 2) maximize();
                else drag();
            };
            title.Children.Add(app);
            Children.Add(title);

            Grid workspace = new Grid { Margin = new Thickness(12, 12, 0, 0) };
            workspace.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(184) });
            workspace.ColumnDefinitions.Add(new ColumnDefinition());
            Place(this, workspace, 1, 0);
            DockPanel rail = new DockPanel { Margin = new Thickness(0, 0, 12, 8), LastChildFill = false };
            workspace.Children.Add(rail);
            StackPanel navigation = new StackPanel();
            DockPanel.SetDock(navigation, Dock.Top);
            rail.Children.Add(navigation);
            Grid content = new Grid { Margin = new Thickness(2, 0, 0, 0) };
            content.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            content.RowDefinitions.Add(new RowDefinition());
            Place(workspace, content, 0, 1);
            heading = Text("", 28, TextBrush);
            heading.FontWeight = FontWeights.SemiBold;
            heading.Margin = new Thickness(0, 0, 16, 10);
            content.Children.Add(heading);
            scroll = new ScrollViewer { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled };
            Place(content, scroll, 1, 0);

            RadioButton home = Nav("Home", "\uE80F");
            navigation.Children.Add(home);
            navigation.Children.Add(Nav("Graphics", "\uE7F4"));
            navigation.Children.Add(Nav("Performance", "\uE945"));
            navigation.Children.Add(Nav("Advanced", "\uE713"));
            StackPanel tools = new StackPanel();
            DockPanel.SetDock(tools, Dock.Bottom);
            rail.Children.Add(tools);
            tools.Children.Add(NavAction("Controls", "\uE765", controls));
            tools.Children.Add(NavAction("Desktop shortcut", "\uE8A7", shortcut));
            tools.Children.Add(NavAction("Logs", "\uE9F9", logs));

            Grid footer = new Grid { Margin = new Thickness(14, 0, 14, 0) };
            footer.ColumnDefinitions.Add(new ColumnDefinition());
            footer.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            footer.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            status = Text("", 12, Secondary);
            status.Margin = new Thickness(0, 0, 12, 0);
            status.TextWrapping = TextWrapping.Wrap;
            AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
            footer.Children.Add(status);
            Button launchButton = ActionButton("Launch game", true, launch);
            launchButton.IsDefault = true;
            extra.IsKeyboardFocusWithinChanged += delegate { launchButton.IsDefault = !extra.IsKeyboardFocusWithin; };
            launchButton.Margin = new Thickness(0, 0, 8, 0);
            Place(footer, launchButton, 0, 1);
            Place(footer, ActionButton("Close", false, close), 0, 2);
            Place(this, new Border { BorderBrush = ColorBrush("#383838"), BorderThickness = new Thickness(0, 1, 0, 0), Child = footer }, 2, 0);
            home.IsChecked = true;
        }

        public string ExtraText { get { return extra.Text; } }
        public string Status { set { status.Text = value; } }
        public void SetPaths(string game, string streamline, string cache)
        {
            gamePath.Text = game;
            streamlinePath.Text = streamline;
            cachePath.Text = cache;
        }

        public static readonly ImageSource AppMark = MakeMark();

        static ImageSource MakeMark()
        {
            DrawingGroup image = new DrawingGroup();
            using (DrawingContext drawing = image.Open())
            {
                drawing.DrawRoundedRectangle(ColorBrush("#283B4B"), new Pen(ColorBrush("#4D6B81"), 1),
                    new Rect(.5, .5, 19, 19), 4, 4);
                Pen ice = new Pen(AccentBrush, 1.2) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round };
                for (int i = 0; i < 6; ++i)
                {
                    drawing.PushTransform(new RotateTransform(60 * i, 10, 10));
                    drawing.DrawLine(ice, new Point(10, 10), new Point(10, 3.6));
                    drawing.DrawLine(ice, new Point(10, 6.1), new Point(8, 4.5));
                    drawing.DrawLine(ice, new Point(10, 6.1), new Point(12, 4.5));
                    drawing.Pop();
                }
            }
            DrawingImage mark = new DrawingImage(image);
            mark.Freeze();
            return mark;
        }

        public static System.Drawing.Icon MakeAppIcon()
        {
            DrawingVisual visual = new DrawingVisual();
            using (DrawingContext drawing = visual.RenderOpen()) drawing.DrawImage(AppMark, new Rect(0, 0, 32, 32));
            RenderTargetBitmap bitmap = new RenderTargetBitmap(32, 32, 96, 96, PixelFormats.Pbgra32);
            bitmap.Render(visual);
            PngBitmapEncoder encoder = new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(bitmap));
            using (System.IO.MemoryStream stream = new System.IO.MemoryStream())
            {
                encoder.Save(stream);
                stream.Position = 0;
                using (System.Drawing.Bitmap icon = new System.Drawing.Bitmap(stream))
                {
                    IntPtr handle = icon.GetHicon();
                    try { return (System.Drawing.Icon)System.Drawing.Icon.FromHandle(handle).Clone(); }
                    finally { DestroyIcon(handle); }
                }
            }
        }

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        static extern bool DestroyIcon(IntPtr icon);

        static void Place(Grid grid, UIElement item, int row, int column)
        {
            SetRow(item, row);
            SetColumn(item, column);
            grid.Children.Add(item);
        }

        static Brush ColorBrush(string color)
        {
            SolidColorBrush brush = new SolidColorBrush((Color)ColorConverter.ConvertFromString(color));
            brush.Freeze();
            return brush;
        }

        static TextBlock Text(string value, double size, Brush brush)
        {
            return new TextBlock { Text = value, FontFamily = UiFont, FontSize = size, Foreground = brush, VerticalAlignment = VerticalAlignment.Center };
        }

        static TextBlock Glyph(string value, double size, Brush brush)
        {
            TextBlock glyph = Text(value, size, brush);
            glyph.FontFamily = Icons;
            return glyph;
        }

        Button ActionButton(string label, bool accent, Action action)
        {
            Button b = new Button { Content = label, Style = (Style)Resources[accent ? "Primary" : "Action"], MinWidth = 76 };
            b.Click += delegate { action(); };
            return b;
        }

        Button CaptionButton(string symbol, string name, Action action)
        {
            Button b = new Button { Content = Glyph(symbol, 11, TextBrush), Style = (Style)Resources[name == "Close" ? "CaptionClose" : "Caption"], Width = 46, Height = 34 };
            AutomationProperties.SetName(b, name);
            b.Click += delegate { action(); };
            return b;
        }

        RadioButton Nav(string name, string symbol)
        {
            RadioButton b = new RadioButton { Style = (Style)Resources["Nav"], GroupName = "Page" };
            b.Content = NavLabel(name, symbol);
            AutomationProperties.SetName(b, name);
            b.Checked += delegate { OpenPage(name); };
            return b;
        }

        Button NavAction(string name, string symbol, Action action)
        {
            Button b = new Button { Style = (Style)Resources["NavAction"], Content = NavLabel(name, symbol) };
            AutomationProperties.SetName(b, name);
            b.Click += delegate { action(); };
            return b;
        }

        static StackPanel NavLabel(string name, string symbol)
        {
            StackPanel label = new StackPanel { Orientation = Orientation.Horizontal };
            TextBlock icon = Glyph(symbol, 16, TextBrush);
            icon.Width = 30;
            label.Children.Add(icon);
            label.Children.Add(Text(name, 14, TextBrush));
            return label;
        }

        void OpenPage(string page)
        {
            heading.Text = page;
            StackPanel rows = new StackPanel { Margin = new Thickness(0, 0, 14, 14) };
            scroll.Content = rows;
            choices.Clear();
            if (page == "Home")
            {
                Intro(rows, "Set up your folders and launch your own copy of the game. No game files are included.", "Game setup");
                rows.Children.Add(PathRow("Game folder", "The folder containing the game executable.", gamePath, pickGame));
                rows.Children.Add(PathRow("Streamline folder", "Optional NVIDIA SDK files for DLSS and Frame Generation.", streamlinePath, pickStreamline));
                rows.Children.Add(PathRow("Cache folder", "Where translated shaders and pipelines are stored.", cachePath, pickCache));
                Group(rows, "Settings");
                rows.Children.Add(OptionRow("Recommended settings", "Check this PC and review suggested settings before applying them.",
                    ActionButton("Review", false, recommend), null));
            }
            else if (page == "Graphics")
            {
                Intro(rows, "Configure the game's display, upscaling, and visual quality.", "Display and rendering");
                AddChoices(rows, "resolution", "dlss", "framegen", "display", "water", "ambient", "fps");
            }
            else if (page == "Performance")
            {
                Intro(rows, "Tune memory budgets, worker threads, and GPU submission.", "Memory and textures");
                AddChoices(rows, "texturemaxside", "ownupscale", "smallscene", "upscalejitter", "vram", "textures", "ownership", "windowgrid", "memlayout", "readtrack", "cardtimes", "texturerecheck", "wcback", "poolcompact", "cardpriority", "brake", "replaced", "commitcap");
                Group(rows, "Processor and GPU");
                AddChoices(rows, "cpu", "copythreads", "uploads", "copyback", "submitorder", "listpriority", "refreshfilter", "viewshards", "pipereuse", "priority");
            }
            else
            {
                Intro(rows, "Manage profiles, diagnostics, and manual runtime switches.", "Profile and diagnostics");
                AddChoices(rows, "profile", "build", "log");
                Group(rows, "Further switches");
                TextBlock instructions = Text("One NAME=value per line, for example AMBIENT=0.6. VICTORY_ is added for you. These override the settings above.", 12, Tertiary);
                instructions.TextWrapping = TextWrapping.Wrap;
                instructions.Margin = new Thickness(0, 0, 0, 8);
                if (extra.Parent != null) ((Panel)extra.Parent).Children.Remove(extra);
                StackPanel editor = new StackPanel();
                editor.Children.Add(instructions);
                editor.Children.Add(extra);
                rows.Children.Add(CardSurface(editor));
            }
            SyncChoices();
            scroll.ScrollToTop();
        }

        static void Intro(Panel rows, string text, string group)
        {
            TextBlock summary = Text(text, 14, Secondary);
            summary.TextWrapping = TextWrapping.Wrap;
            rows.Children.Add(summary);
            Group(rows, group);
        }

        static void Group(Panel rows, string name)
        {
            TextBlock group = Text(name, 20, TextBrush);
            group.FontWeight = FontWeights.Medium;
            group.Margin = new Thickness(0, 16, 0, 0);
            rows.Children.Add(group);
        }

        static TextBlock PathText()
        {
            TextBlock path = Text("", 12, Tertiary);
            path.Margin = new Thickness(0, 2, 0, 0);
            path.TextTrimming = TextTrimming.CharacterEllipsis;
            path.SetBinding(ToolTipProperty, new System.Windows.Data.Binding("Text") { Source = path });
            return path;
        }

        Border PathRow(string title, string description, TextBlock path, Action pick)
        {
            if (path.Parent != null) ((Panel)path.Parent).Children.Remove(path);
            Button change = ActionButton("Change…", false, pick);
            AutomationProperties.SetName(change, "Change " + title);
            Border tile = OptionRow(title, description, change, null);
            ((Panel)((Grid)tile.Child).Children[0]).Children.Add(path);
            return tile;
        }

        void AddChoices(Panel rows, params string[] keys)
        {
            foreach (string key in keys)
            {
                Opt option = Array.Find(options, delegate(Opt value) { return value.Key == key; });
                AddChoice(rows, option, Descriptions[key]);
            }
        }

        static readonly Dictionary<string, string> Descriptions = new Dictionary<string, string> {
            { "resolution", "Choose the output resolution and console profile used by the game." },
            { "dlss", "Use NVIDIA DLSS to upscale a lower-resolution scene. Requires Streamline." },
            { "framegen", "Generate additional frames for smoother motion." },
            { "display", "Choose how the game is displayed on your screen." },
            { "water", "Adjust how water and its lighting are rendered." },
            { "ambient", "Adjust the brightness of dark areas." },
            { "fps", "Set the target frame rate used by the game." },
            { "vram", "Adjust the graphics memory budget." },
            { "textures", "Choose how the layer loads textures." },
            { "ownership", "Choose whether copies are kept on both sides or read from RAM." },
            { "windowgrid", "Choose the size of address windows used for game memory outside buffers." },
            { "memlayout", "Choose how copies of game memory outside buffers are split." },
            { "readtrack", "Choose whether textures nothing reads give up card memory." },
            { "cardtimes", "Log where the graphics card spends each frame." },
            { "texturerecheck", "Keep checking visible textures the game may repaint. Shorter spacing costs more; the cost is unmeasured." },
            { "wcback", "Allow writes from large write-combined copies to go back to game memory." },
            { "poolcompact", "Free sparsely used texture blocks when the card is over budget." },
            { "smallscene", "Render a 960x540 scene and upscale it. Only applies with the 1080p Series S profile." },
            { "upscalejitter", "Try only for one-pixel tremble with Frosthound upscale. The shift direction is unverified." },
            { "texturemaxside", "Keep eligible compressed textures on the card from the mip level at or below the chosen side length, in texels." },
            { "ownupscale", "Use Frosthound's simple upscale pass at 1280x720 on the Series S profile. Edges may shimmer more." },
            { "cardpriority", "Set the residency priority of buffers in graphics memory." },
            { "brake", "Delay new allocations when system memory is low." },
            { "replaced", "Choose when to release replaced texture copies." },
            { "commitcap", "Cap the layer process's committed memory." },
            { "cpu", "Set worker counts for command translation and pipeline creation." },
            { "copythreads", "Set worker counts for upload and copy-back work." },
            { "uploads", "Choose how changed buffers are uploaded to the GPU." },
            { "copyback", "Choose which GPU results are copied back to RAM." },
            { "submitorder", "Choose the order in which GPU work is submitted." },
            { "listpriority", "Set the priority of command-list worker threads." },
            { "refreshfilter", "Skip unchanged buffers before dispatching refresh work." },
            { "viewshards", "Choose how GPU resource view lookups are shared." },
            { "pipereuse", "Reuse a resolved pipeline within the same indirect draw." },
            { "priority", "Set the Windows priority of the running game process." },
            { "profile", "Use a separate set of saves and game settings." },
            { "build", "Choose the release or diagnostics layer." },
            { "log", "Choose how much detail is written to the log." }
        };

        void AddChoice(Panel rows, Opt option, string description)
        {
            int on = Array.IndexOf(option.Values, "on"), off = Array.IndexOf(option.Values, "off");
            if (option.Values.Length == 2 && on >= 0 && off >= 0)
            {
                ToggleButton toggle = new ToggleButton { Style = (Style)Resources["Switch"], VerticalAlignment = VerticalAlignment.Center };
                AutomationProperties.SetName(toggle, option.Label);
                TextBlock label = Text("", 12, Secondary);
                label.Margin = new Thickness(0, 0, 10, 0);
                StackPanel switches = new StackPanel { Orientation = Orientation.Horizontal };
                switches.Children.Add(label);
                switches.Children.Add(toggle);
                toggle.Checked += delegate { Pick(option, on); };
                toggle.Unchecked += delegate { Pick(option, off); };
                choices.Add(option.Key, delegate(int index, bool enabled) {
                    toggle.IsChecked = index == on;
                    toggle.IsEnabled = enabled;
                    label.Text = option.Names[index];
                });
                rows.Children.Add(OptionRow(option.Label, description, switches, delegate { return OptionChoice.Hint(store, card, option); }));
                return;
            }
            ComboBox choice = new ComboBox { ItemsSource = option.Names, Width = 265, Style = (Style)Resources["Choice"] };
            AutomationProperties.SetName(choice, option.Label);
            choice.PreviewMouseWheel += delegate(object sender, MouseWheelEventArgs e) { if (!choice.IsDropDownOpen) { e.Handled = true; scroll.ScrollToVerticalOffset(scroll.VerticalOffset - e.Delta); } };
            choice.SelectionChanged += delegate { Pick(option, choice.SelectedIndex); };
            choices.Add(option.Key, delegate(int index, bool enabled) { choice.SelectedIndex = index; choice.IsEnabled = enabled; });
            rows.Children.Add(OptionRow(option.Label, description, choice, delegate { return OptionChoice.Hint(store, card, option); }));
        }

        void Pick(Opt option, int index)
        {
            if (syncing || index < 0) return;
            OptionChoice.Apply(store, option, index);
            SyncChoices();
        }

        public void SyncChoices()
        {
            syncing = true;
            foreach (Opt option in options)
            {
                Action<int, bool> choice;
                if (!choices.TryGetValue(option.Key, out choice)) continue;
                choice(OptionChoice.Index(store, option), OptionChoice.Enabled(store, card, option));
            }
            syncing = false;
        }

        Border OptionRow(string label, string description, FrameworkElement control, Func<string> help)
        {
            Grid row = new Grid();
            row.ColumnDefinitions.Add(new ColumnDefinition());
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            StackPanel details = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            StackPanel headline = new StackPanel { Orientation = Orientation.Horizontal };
            headline.Children.Add(Text(label, 14, TextBrush));
            if (help != null)
            {
                Button more = new Button { Content = Glyph("\uE897", 13, AccentBrush), Style = (Style)Resources["Caption"], Width = 22, Height = 20, ToolTip = "More information" };
                AutomationProperties.SetName(more, "More information about " + label);
                more.Click += delegate { ShowDetails(label, help()); };
                headline.Children.Add(more);
            }
            details.Children.Add(headline);
            if (description != null)
            {
                TextBlock summary = Text(description, 12, Tertiary);
                summary.Margin = new Thickness(0, 2, 0, 0);
                summary.TextWrapping = TextWrapping.Wrap;
                details.Children.Add(summary);
            }
            row.Children.Add(details);
            control.Margin = new Thickness(16, 0, 0, 0);
            control.VerticalAlignment = VerticalAlignment.Center;
            Place(row, control, 0, 1);
            return CardSurface(row);
        }

        static Border CardSurface(UIElement content)
        {
            return new Border { Background = CardBrush, BorderBrush = Stroke, BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(4),
                Padding = new Thickness(16, 12, 16, 12), Margin = new Thickness(0, 8, 0, 0), MinHeight = 63, Child = content };
        }

        void ShowDetails(string label, string help)
        {
            Window dialog = new Window { Title = label, Width = 550, Height = 338, ResizeMode = ResizeMode.NoResize, ShowInTaskbar = false,
                WindowStyle = WindowStyle.None, Background = BackgroundBrush, WindowStartupLocation = WindowStartupLocation.CenterOwner };
            HwndSource source = PresentationSource.FromVisual(this) as HwndSource;
            if (source != null) new WindowInteropHelper(dialog).Owner = GetAncestor(source.Handle, 2);
            DockPanel container = new DockPanel { Margin = new Thickness(20, 14, 20, 16) };
            TextBlock title = Text(label, 22, TextBrush);
            title.FontWeight = FontWeights.SemiBold;
            title.Margin = new Thickness(0, 0, 0, 12);
            title.MouseLeftButtonDown += delegate { dialog.DragMove(); };
            DockPanel.SetDock(title, Dock.Top);
            container.Children.Add(title);
            Button close = ActionButton("Close", false, dialog.Close);
            close.IsCancel = true;
            close.HorizontalAlignment = HorizontalAlignment.Right;
            close.Margin = new Thickness(0, 12, 0, 0);
            DockPanel.SetDock(close, Dock.Bottom);
            container.Children.Add(close);
            TextBlock copy = Text(help, 14, Secondary);
            copy.TextWrapping = TextWrapping.Wrap;
            container.Children.Add(new ScrollViewer { Content = copy, VerticalScrollBarVisibility = ScrollBarVisibility.Auto });
            dialog.Content = new Border { BorderBrush = ColorBrush("#515151"), BorderThickness = new Thickness(1), Child = container };
            dialog.ShowDialog();
        }

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        static extern IntPtr GetAncestor(IntPtr handle, uint flags);

        const string Styles = @"
<ResourceDictionary xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation'
 xmlns:x='http://schemas.microsoft.com/winfx/2006/xaml'>
 <Style x:Key='Action' TargetType='Button'>
    <Setter Property='FocusVisualStyle' Value='{x:Null}'/><Setter Property='Foreground' Value='White'/>
    <Setter Property='FontFamily' Value='Segoe UI Variable Text, Segoe UI'/><Setter Property='FontSize' Value='14'/>
    <Setter Property='Height' Value='34'/><Setter Property='VerticalAlignment' Value='Center'/><Setter Property='Padding' Value='12,0'/>
    <Setter Property='Background' Value='#2D2D2D'/><Setter Property='BorderBrush' Value='#3D3D3D'/>
    <Setter Property='Template'><Setter.Value><ControlTemplate TargetType='Button'>
      <Border Name='Surface' CornerRadius='4' BorderThickness='1' BorderBrush='{TemplateBinding BorderBrush}' Background='{TemplateBinding Background}' Padding='{TemplateBinding Padding}'>
        <ContentPresenter HorizontalAlignment='Center' VerticalAlignment='Center'/>
      </Border>
      <ControlTemplate.Triggers>
        <Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Surface' Property='Opacity' Value='.83'/></Trigger>
        <Trigger Property='IsPressed' Value='True'><Setter TargetName='Surface' Property='Opacity' Value='.70'/></Trigger>
        <Trigger Property='IsKeyboardFocused' Value='True'><Setter TargetName='Surface' Property='BorderBrush' Value='White'/></Trigger>
      </ControlTemplate.Triggers>
    </ControlTemplate></Setter.Value></Setter>
 </Style>
 <Style x:Key='Primary' TargetType='Button' BasedOn='{StaticResource Action}'>
    <Setter Property='Background' Value='#9BD8FA'/><Setter Property='BorderBrush' Value='#B6E0F8'/><Setter Property='Foreground' Value='#161616'/>
 </Style>
 <Style x:Key='Caption' TargetType='Button' BasedOn='{StaticResource Action}'>
    <Setter Property='Background' Value='Transparent'/><Setter Property='BorderBrush' Value='Transparent'/><Setter Property='Padding' Value='0'/>
    <Style.Triggers><Trigger Property='IsMouseOver' Value='True'><Setter Property='Background' Value='#383838'/></Trigger></Style.Triggers>
 </Style>
 <Style x:Key='CaptionClose' TargetType='Button' BasedOn='{StaticResource Caption}'>
    <Style.Triggers><Trigger Property='IsMouseOver' Value='True'><Setter Property='Background' Value='#C42B1C'/></Trigger></Style.Triggers>
 </Style>
 <Style x:Key='NavAction' TargetType='Button'>
    <Setter Property='Height' Value='36'/><Setter Property='Margin' Value='0,0,0,4'/><Setter Property='FocusVisualStyle' Value='{x:Null}'/>
    <Setter Property='Template'><Setter.Value><ControlTemplate TargetType='Button'>
      <Border Name='Item' Background='Transparent' CornerRadius='4' BorderThickness='1' BorderBrush='Transparent'>
        <ContentPresenter Margin='12,0,0,0' VerticalAlignment='Center'/>
      </Border>
      <ControlTemplate.Triggers>
        <Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Item' Property='Background' Value='#292929'/></Trigger>
        <Trigger Property='IsKeyboardFocused' Value='True'><Setter TargetName='Item' Property='BorderBrush' Value='#888888'/></Trigger>
      </ControlTemplate.Triggers>
    </ControlTemplate></Setter.Value></Setter>
 </Style>
 <Style x:Key='Nav' TargetType='RadioButton'>
    <Setter Property='Height' Value='36'/><Setter Property='Margin' Value='0,0,0,4'/><Setter Property='FocusVisualStyle' Value='{x:Null}'/>
    <Setter Property='Template'><Setter.Value><ControlTemplate TargetType='RadioButton'>
      <Border Name='Item' Background='Transparent' CornerRadius='4' BorderThickness='1' BorderBrush='Transparent'>
        <Grid><Border Name='Pill' Visibility='Collapsed' Width='3' Height='16' CornerRadius='2' Background='#9BD8FA' HorizontalAlignment='Left' VerticalAlignment='Center'/>
        <ContentPresenter Margin='12,0,0,0' VerticalAlignment='Center'/></Grid>
      </Border>
      <ControlTemplate.Triggers>
        <Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Item' Property='Background' Value='#292929'/></Trigger>
        <Trigger Property='IsChecked' Value='True'><Setter TargetName='Item' Property='Background' Value='#2D2D2D'/><Setter TargetName='Pill' Property='Visibility' Value='Visible'/></Trigger>
        <Trigger Property='IsKeyboardFocused' Value='True'><Setter TargetName='Item' Property='BorderBrush' Value='#888888'/></Trigger>
      </ControlTemplate.Triggers>
    </ControlTemplate></Setter.Value></Setter>
 </Style>
 <Style TargetType='ScrollBar'>
    <Setter Property='Width' Value='12'/><Setter Property='Background' Value='#202020'/>
    <Setter Property='Template'><Setter.Value><ControlTemplate TargetType='ScrollBar'>
      <Grid Background='{TemplateBinding Background}'>
        <Track Name='PART_Track' IsDirectionReversed='True'>
          <Track.DecreaseRepeatButton><RepeatButton Command='ScrollBar.PageUpCommand' Focusable='False' Opacity='0'/></Track.DecreaseRepeatButton>
          <Track.Thumb><Thumb MinHeight='18'><Thumb.Template><ControlTemplate TargetType='Thumb'>
            <Border Name='Grip' Background='#686868' CornerRadius='2' Margin='4,2'/>
            <ControlTemplate.Triggers><Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Grip' Property='Background' Value='#999999'/></Trigger></ControlTemplate.Triggers>
          </ControlTemplate></Thumb.Template></Thumb></Track.Thumb>
          <Track.IncreaseRepeatButton><RepeatButton Command='ScrollBar.PageDownCommand' Focusable='False' Opacity='0'/></Track.IncreaseRepeatButton>
        </Track>
      </Grid>
    </ControlTemplate></Setter.Value></Setter>
 </Style>
 <Style x:Key='Editor' TargetType='TextBox'>
    <Setter Property='Foreground' Value='White'/><Setter Property='FontFamily' Value='Consolas'/>
    <Setter Property='FontSize' Value='13'/><Setter Property='CaretBrush' Value='White'/>
    <Setter Property='Template'><Setter.Value><ControlTemplate TargetType='TextBox'>
      <Border Name='Entry' Background='#232323' BorderBrush='#505050' BorderThickness='1' CornerRadius='4' Padding='8,5'>
        <ScrollViewer Name='PART_ContentHost'/>
      </Border>
      <ControlTemplate.Triggers>
        <Trigger Property='IsKeyboardFocused' Value='True'><Setter TargetName='Entry' Property='BorderBrush' Value='#9BD8FA'/></Trigger>
      </ControlTemplate.Triggers>
    </ControlTemplate></Setter.Value></Setter>
 </Style>
 <Style x:Key='Switch' TargetType='ToggleButton'>
    <Setter Property='Width' Value='40'/><Setter Property='Height' Value='20'/>
    <Setter Property='Template'><Setter.Value><ControlTemplate TargetType='ToggleButton'>
      <Border Name='Track' Background='#232323' BorderThickness='1' BorderBrush='#A8FFFFFF' CornerRadius='10' Padding='4,0'>
        <Ellipse Name='Knob' Fill='#C5FFFFFF' Width='12' Height='12' HorizontalAlignment='Left' VerticalAlignment='Center'/>
      </Border>
      <ControlTemplate.Triggers>
        <Trigger Property='IsChecked' Value='True'><Setter TargetName='Track' Property='Background' Value='#9BD8FA'/><Setter TargetName='Track' Property='BorderBrush' Value='#9BD8FA'/><Setter TargetName='Knob' Property='HorizontalAlignment' Value='Right'/><Setter TargetName='Knob' Property='Fill' Value='#202020'/></Trigger>
        <Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Knob' Property='Width' Value='14'/><Setter TargetName='Knob' Property='Height' Value='14'/></Trigger>
      </ControlTemplate.Triggers>
    </ControlTemplate></Setter.Value></Setter>
 </Style>
 <Style x:Key='Choice' TargetType='ComboBox'>
    <Setter Property='Foreground' Value='White'/><Setter Property='FontFamily' Value='Segoe UI Variable Text, Segoe UI'/><Setter Property='FontSize' Value='14'/>
    <Setter Property='Height' Value='32'/><Setter Property='MaxDropDownHeight' Value='250'/><Setter Property='ScrollViewer.CanContentScroll' Value='True'/>
    <Setter Property='ItemContainerStyle'><Setter.Value><Style TargetType='ComboBoxItem'>
      <Setter Property='Foreground' Value='White'/><Setter Property='Padding' Value='10,7'/>
      <Setter Property='Template'><Setter.Value><ControlTemplate TargetType='ComboBoxItem'>
        <Border Name='Option' CornerRadius='4' Margin='3,1' Padding='{TemplateBinding Padding}' Background='Transparent'><ContentPresenter/></Border>
        <ControlTemplate.Triggers><Trigger Property='IsSelected' Value='True'><Setter TargetName='Option' Property='Background' Value='#434343'/></Trigger><Trigger Property='IsHighlighted' Value='True'><Setter TargetName='Option' Property='Background' Value='#4C4C4C'/></Trigger></ControlTemplate.Triggers>
      </ControlTemplate></Setter.Value></Setter>
    </Style></Setter.Value></Setter>
    <Setter Property='Template'><Setter.Value><ControlTemplate TargetType='ComboBox'>
      <Grid>
        <ToggleButton Focusable='False' ClickMode='Press' IsChecked='{Binding IsDropDownOpen, RelativeSource={RelativeSource TemplatedParent}, Mode=TwoWay}'>
          <ToggleButton.Template><ControlTemplate TargetType='ToggleButton'>
            <Border Name='Face' Background='#0DFFFFFF' BorderThickness='1' BorderBrush='#46FFFFFF' CornerRadius='4'/>
            <ControlTemplate.Triggers><Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Face' Property='Background' Value='#22FFFFFF'/></Trigger></ControlTemplate.Triggers>
          </ControlTemplate></ToggleButton.Template>
        </ToggleButton>
        <TextBlock Text='{TemplateBinding SelectionBoxItem}' TextTrimming='CharacterEllipsis' VerticalAlignment='Center' Margin='11,0,32,0' IsHitTestVisible='False'/>
        <Path Data='M 0,0 L 4,4 L 8,0' Stroke='#C5FFFFFF' StrokeThickness='1' Margin='0,0,12,0' HorizontalAlignment='Right' VerticalAlignment='Center' IsHitTestVisible='False'/>
        <Popup Name='PART_Popup' Placement='Bottom' IsOpen='{TemplateBinding IsDropDownOpen}' AllowsTransparency='True' Focusable='False' PopupAnimation='Fade'>
          <Border Background='#292929' BorderBrush='#575757' BorderThickness='1' CornerRadius='5' MinWidth='{TemplateBinding ActualWidth}' MaxHeight='{TemplateBinding MaxDropDownHeight}'>
            <ScrollViewer CanContentScroll='True'><ItemsPresenter/></ScrollViewer>
          </Border>
        </Popup>
      </Grid>
      <ControlTemplate.Triggers>
        <Trigger Property='IsEnabled' Value='False'><Setter Property='Opacity' Value='.46'/></Trigger>
      </ControlTemplate.Triggers>
    </ControlTemplate></Setter.Value></Setter>
 </Style>
</ResourceDictionary>";
    }
}
